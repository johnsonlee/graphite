//! Multi-graph registry with lease-based hot reload.
//!
//! A graph being replaced or removed is *retired*, not dropped: in-flight queries keep
//! their lease and run to completion against the old snapshot, while new requests see
//! the replacement. The old graph is released when its last lease closes.

use graphite_cypher::engine::{CancelToken, CheckedAdjacency, Source};
#[cfg(test)]
use graphite_storage::node::TAG_CALL_SITE_NODE;
use graphite_storage::Graph;
use parking_lot::Mutex;
use serde_json::{json, Value as J};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadMode {
    Eager,
    Mapped,
    Auto,
}

impl LoadMode {
    pub fn parse(raw: &str) -> Result<LoadMode, String> {
        match raw.to_ascii_uppercase().as_str() {
            "EAGER" => Ok(LoadMode::Eager),
            "MAPPED" => Ok(LoadMode::Mapped),
            "AUTO" => Ok(LoadMode::Auto),
            other => Err(format!(
                "No enum constant io.johnsonlee.graphite.webgraph.GraphStore.LoadMode.{other}"
            )),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            LoadMode::Eager => "EAGER",
            LoadMode::Mapped => "MAPPED",
            LoadMode::Auto => "AUTO",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GraphStats {
    pub nodes: i64,
    pub edges: i64,
    pub methods: i64,
    pub call_sites: i64,
}

impl GraphStats {
    pub fn of(g: &Graph) -> GraphStats {
        GraphStats {
            nodes: g.node_count() as i64,
            edges: g.edge_count() as i64,
            methods: g.method_count() as i64,
            call_sites: g.count_by_tag(graphite_storage::node::TAG_CALL_SITE_NODE) as i64,
        }
    }
    pub fn plus(self, o: GraphStats) -> GraphStats {
        GraphStats {
            nodes: self.nodes + o.nodes,
            edges: self.edges + o.edges,
            methods: self.methods + o.methods,
            call_sites: self.call_sites + o.call_sites,
        }
    }
    pub fn to_api_map(self) -> J {
        json!({
            "nodes": self.nodes,
            "edges": self.edges,
            "methods": self.methods,
            "callSites": self.call_sites,
        })
    }
}

pub struct ServedGraph {
    pub id: String,
    pub path: PathBuf,
    pub load_mode: LoadMode,
    pub loaded_at: String,
    pub stats: GraphStats,
    pub generation: u64,
    pub graph: Arc<Graph>,
    /// The content fingerprint (see `graphite_storage::container::fingerprint_of`),
    /// `None` when it could not be computed.
    pub fingerprint: Option<String>,
}

impl ServedGraph {
    pub fn to_api_map(&self) -> J {
        json!({
            "id": self.id,
            "path": self.path.display().to_string(),
            "loadMode": self.load_mode.name(),
            "loadedAt": self.loaded_at,
            "nodes": self.stats.nodes,
            "edges": self.stats.edges,
            "methods": self.stats.methods,
            "callSites": self.stats.call_sites,
        })
    }
}

/// A borrowed graph. Holding one keeps the snapshot alive across a replace.
#[derive(Clone)]
pub struct GraphLease {
    pub id: String,
    pub graph: Arc<Graph>,
    pub stats: GraphStats,
    /// The registry generation of the served graph (see `ServedGraph::generation`).
    pub generation: u64,
}

impl GraphLease {
    pub fn source(&self) -> &graphite_storage::GraphSource {
        self.graph.source()
    }
}

/// The registry and its query handles pin the proof with the same served graph.
#[derive(Clone)]
pub(crate) struct RegisteredGraph {
    pub(crate) served: Arc<ServedGraph>,
    pub(crate) adjacency: Arc<CheckedAdjacency>,
    pub(crate) metadata: Arc<graphite_storage::metadata::CheckedMetadata>,
}

impl RegisteredGraph {
    fn new(served: Arc<ServedGraph>) -> Self {
        Self {
            adjacency: Arc::new(CheckedAdjacency::new(served.graph.clone())),
            metadata: Arc::new(graphite_storage::metadata::CheckedMetadata::new(
                served.graph.clone(),
            )),
            served,
        }
    }

    fn lease(&self) -> GraphLease {
        GraphLease {
            id: self.id.clone(),
            graph: self.graph.clone(),
            stats: self.stats,
            generation: self.generation,
        }
    }
}

impl std::ops::Deref for RegisteredGraph {
    type Target = ServedGraph;
    fn deref(&self) -> &ServedGraph {
        &self.served
    }
}

pub(crate) type RegisteredSources = (Vec<Source>, Vec<Arc<CheckedAdjacency>>);

pub struct GraphRegistry {
    data_dir: PathBuf,
    default_mode: LoadMode,
    graphs: Mutex<BTreeMap<String, RegisteredGraph>>,
    next_generation: AtomicU64,
}

/// `Regex("[A-Za-z0-9][A-Za-z0-9._-]{0,127}")` on the trimmed id.
pub fn validate_graph_id(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    let bytes = id.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 128
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(id.to_string())
    } else {
        Err(format!(
            "Invalid graph id '{raw}'. Use 1-128 chars: letters, digits, dot, underscore, or dash."
        ))
    }
}

impl GraphRegistry {
    pub fn new(data_dir: PathBuf, default_mode: LoadMode) -> GraphRegistry {
        GraphRegistry {
            data_dir,
            default_mode,
            graphs: Mutex::new(BTreeMap::new()),
            next_generation: AtomicU64::new(1),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn default_mode(&self) -> LoadMode {
        self.default_mode
    }

    pub fn resolve_path(&self, p: &Path) -> PathBuf {
        if p.is_absolute() {
            normalize(p)
        } else {
            normalize(&self.data_dir.join(p))
        }
    }

    pub fn load(
        &self,
        id: &str,
        path: &Path,
        mode: Option<LoadMode>,
    ) -> Result<Arc<ServedGraph>, String> {
        let registered = self.prepare(id, path, mode, None)?;
        let served = registered.served.clone();
        let retired = self.graphs.lock().insert(served.id.clone(), registered);
        drop(retired);
        Ok(served)
    }

    /// Prepare a complete graph without making it visible to readers.
    pub(crate) fn prepare(
        &self,
        id: &str,
        path: &Path,
        mode: Option<LoadMode>,
        cancel: Option<&Arc<CancelToken>>,
    ) -> Result<RegisteredGraph, String> {
        let id = validate_graph_id(id)?;
        let resolved = self.resolve_path(path);
        // A directory or a .graphite container; the message is the Kotlin server's,
        // byte for byte, because the differential harness compares error bodies.
        if !resolved.exists() {
            return Err(format!(
                "Graph path is not a directory: {}",
                resolved.display()
            ));
        }
        let mode = mode.unwrap_or(self.default_mode);
        // Load before taking the lock so a slow load never blocks readers.
        let graph = if cancel.is_none() {
            Graph::load_for_fingerprinting(&resolved)
        } else {
            Graph::load(&resolved)
        }
        .map_err(|e| e.to_string())?;
        let stats = GraphStats::of(&graph);
        // Hashes every file once per load; what `graphite_graph_info` reports.
        let fingerprint = if cancel.is_none() {
            graph.source().fingerprint_for_startup()
        } else {
            graph.source().fingerprint()
        }
        .ok();
        let (graph, adjacency) = CheckedAdjacency::prepare_registration(&id, graph, cancel)
            .map_err(|error| error.to_string())?;
        let served = Arc::new(ServedGraph {
            id,
            path: resolved,
            load_mode: mode,
            loaded_at: now_iso8601(),
            stats,
            generation: self.next_generation.fetch_add(1, Ordering::SeqCst),
            graph,
            fingerprint,
        });
        let metadata = Arc::new(graphite_storage::metadata::CheckedMetadata::new(
            served.graph.clone(),
        ));
        Ok(RegisteredGraph {
            served,
            adjacency: Arc::new(adjacency),
            metadata,
        })
    }

    pub fn unload(&self, id: &str) -> Result<bool, String> {
        Ok(self.take(id)?.is_some())
    }

    /// Remove a graph and hand it back, so a caller can restore it if what follows
    /// the removal fails.
    pub fn take(&self, id: &str) -> Result<Option<Arc<ServedGraph>>, String> {
        let id = validate_graph_id(id)?;
        Ok(self
            .graphs
            .lock()
            .remove(id.as_str())
            .map(|entry| entry.served))
    }

    /// Put a removed graph back under its id, keeping its generation.
    pub fn restore(&self, served: Arc<ServedGraph>) {
        self.graphs
            .lock()
            .insert(served.id.clone(), RegisteredGraph::new(served));
    }

    pub fn describe(&self, id: &str) -> Result<Option<Arc<ServedGraph>>, String> {
        let id = validate_graph_id(id)?;
        Ok(self
            .graphs
            .lock()
            .get(id.as_str())
            .map(|s| s.served.clone()))
    }

    pub fn list(&self) -> Vec<Arc<ServedGraph>> {
        self.graphs
            .lock()
            .values()
            .map(|s| s.served.clone())
            .collect()
    }

    pub fn ids(&self) -> Vec<String> {
        self.graphs.lock().keys().cloned().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.graphs.lock().is_empty()
    }

    /// Lease one graph by id. `Ok(None)` means the id is valid but not loaded.
    pub fn acquire(&self, id: &str) -> Result<Option<GraphLease>, String> {
        let id = validate_graph_id(id)?;
        Ok(self
            .graphs
            .lock()
            .get(id.as_str())
            .map(RegisteredGraph::lease))
    }

    /// Lease every loaded graph, in sorted id order.
    pub fn acquire_all(&self) -> Vec<GraphLease> {
        self.graphs
            .lock()
            .values()
            .map(RegisteredGraph::lease)
            .collect()
    }

    pub(crate) fn query_graph(&self, id: &str) -> Result<Option<RegisteredGraph>, String> {
        let id = validate_graph_id(id)?;
        Ok(self.graphs.lock().get(id.as_str()).cloned())
    }

    pub(crate) fn query_graphs(&self) -> Vec<RegisteredGraph> {
        self.graphs.lock().values().cloned().collect()
    }

    /// Snapshot all query sources in sorted id order, with request-local ID Arcs.
    /// The graph Arc keeps a removed or replaced snapshot alive just like a lease.
    /// Public leases retain their String ids for API compatibility.
    pub(crate) fn acquire_all_sources(&self) -> RegisteredSources {
        self.graphs
            .lock()
            .iter()
            .map(|(id, served)| {
                (
                    Source {
                        id: Arc::from(id.as_str()),
                        graph: served.graph.clone(),
                    },
                    served.adjacency.clone(),
                )
            })
            .unzip()
    }

    /// Lease the named graphs, preserving caller order and dropping duplicates.
    pub fn acquire_ids(&self, ids: &[String]) -> Result<Vec<GraphLease>, GraphAcquireError> {
        self.select_ids(ids, RegisteredGraph::lease)
    }

    pub(crate) fn query_ids(
        &self,
        ids: &[String],
    ) -> Result<Vec<RegisteredGraph>, GraphAcquireError> {
        self.select_ids(ids, Clone::clone)
    }

    fn select_ids<T>(
        &self,
        ids: &[String],
        select: impl Fn(&RegisteredGraph) -> T,
    ) -> Result<Vec<T>, GraphAcquireError> {
        let map = self.graphs.lock();
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(ids.len());
        for raw in ids {
            let id = validate_graph_id(raw).map_err(GraphAcquireError::Invalid)?;
            if !seen.insert(id.clone()) {
                continue;
            }
            match map.get(id.as_str()) {
                Some(s) => out.push(select(s)),
                None => return Err(GraphAcquireError::NotLoaded(id)),
            }
        }
        Ok(out)
    }

    pub fn totals(&self) -> GraphStats {
        self.graphs
            .lock()
            .values()
            .fold(GraphStats::default(), |acc, s| acc.plus(s.stats))
    }

    pub(crate) fn snapshot(&self) -> BTreeMap<String, RegisteredGraph> {
        self.graphs.lock().clone()
    }

    /// Publish the topology and catalog under one catalog lock, only if all generations
    /// still match the snapshot that was validated. Retired graphs drop outside the lock.
    pub(crate) fn commit_snapshot<T>(
        &self,
        expected: &BTreeMap<String, RegisteredGraph>,
        next: BTreeMap<String, RegisteredGraph>,
        publish: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let mut graphs = self.graphs.lock();
        if graphs.len() != expected.len()
            || graphs.iter().any(|(id, served)| {
                expected
                    .get(id)
                    .is_none_or(|old| old.generation != served.generation)
            })
        {
            return Err("Graph catalog changed while preparing update; retry the request".into());
        }
        let result = publish()?;
        let retired = std::mem::replace(&mut *graphs, next);
        drop(graphs);
        drop(retired);
        Ok(result)
    }

    pub(crate) fn read_catalog<T>(
        &self,
        read: impl FnOnce(&BTreeMap<String, RegisteredGraph>) -> T,
    ) -> T {
        read(&self.graphs.lock())
    }

    /// Map of id to generation, used to detect a stale topology snapshot.
    pub fn catalog_version(&self) -> BTreeMap<String, u64> {
        self.graphs
            .lock()
            .iter()
            .map(|(k, v)| (k.clone(), v.generation))
            .collect()
    }
}

pub enum GraphAcquireError {
    Invalid(String),
    NotLoaded(String),
}

/// Lexical path normalization (no filesystem access, so missing paths still normalize).
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `java.time.Instant.toString()` — ISO-8601 UTC, seconds precision when nanos are zero,
/// otherwise a fraction padded to a multiple of three digits.
pub fn now_iso8601() -> String {
    let now = chrono::Utc::now();
    format_instant(now)
}

pub fn format_instant(t: chrono::DateTime<chrono::Utc>) -> String {
    use chrono::Timelike;
    let nanos = t.nanosecond();
    if nanos == 0 {
        t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
    } else if nanos.is_multiple_of(1_000_000) {
        t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
    } else if nanos.is_multiple_of(1_000) {
        t.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
    } else {
        t.format("%Y-%m-%dT%H:%M:%S%.9fZ").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These are persisted-graph correctness checks, not timing/allocation benchmarks.
    // Run with GRAPHITE_INDEX_FIXTURE, like the existing Explorer graph tests.
    fn fixture_registry() -> Option<(GraphRegistry, PathBuf)> {
        let Some(path) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return None;
        };
        let path = PathBuf::from(path);
        Some((GraphRegistry::new(path.clone(), LoadMode::Mapped), path))
    }

    struct FixtureCopy(PathBuf);

    impl FixtureCopy {
        fn new(path: &Path) -> Self {
            let copy = Self(
                std::env::temp_dir()
                    .join(format!("graphite-registry-proof-{}", uuid::Uuid::new_v4())),
            );
            std::fs::create_dir(&copy.0).unwrap();
            for entry in std::fs::read_dir(path).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_file() {
                    std::fs::copy(entry.path(), copy.0.join(entry.file_name())).unwrap();
                }
            }
            copy
        }

        fn replace_u32(&self, offset: usize, value: u32) {
            let path = self.0.join("graph.nodedata");
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
            std::fs::write(path, bytes).unwrap();
        }
    }

    impl Drop for FixtureCopy {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn catalog_commit_keeps_the_prepared_owner_with_its_generation() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/endpoint-dependencies");
        let registry = GraphRegistry::new(path, LoadMode::Mapped);
        registry.load("g", Path::new("sid.graphite"), None).unwrap();
        let original = registry.query_graph("g").unwrap().unwrap();
        let snapshot = registry.snapshot();
        let prepared = registry
            .prepare("g", Path::new("missing.graphite"), None, None)
            .unwrap();
        let mut next = snapshot.clone();
        next.insert("g".into(), prepared.clone());
        registry
            .commit_snapshot(&snapshot, next, || Ok(()))
            .unwrap();

        let current = registry.query_graph("g").unwrap().unwrap();
        assert_eq!(current.generation, prepared.generation);
        assert!(Arc::ptr_eq(&current.adjacency, &prepared.adjacency));
        assert!(!Arc::ptr_eq(&original.adjacency, &current.adjacency));
    }

    #[test]
    fn call_site_proofs_follow_the_registered_generation_and_decline_damaged_values() {
        let Some((registry, path)) = fixture_registry() else {
            return;
        };
        use graphite_cypher::{engine::Executor, CypherError};
        let original = registry.load("service", &path, None).unwrap();
        assert!(!original.graph.call_site_scalars_certified());
        assert!(original
            .graph
            .query_ordered_call_site(0, || Ok::<_, ()>(()), || Ok(()))
            .unwrap()
            .is_some());
        let ids = original.graph.ids_by_tag(TAG_CALL_SITE_NODE);
        let offset = original.graph.node_offset(ids[0]).unwrap();

        let dir = FixtureCopy::new(&path);
        dir.replace_u32(offset + 5, u32::MAX);
        let replacement = registry.load("service", &dir.0, None).unwrap();
        assert_ne!(original.generation, replacement.generation);
        assert!(!replacement.graph.call_site_scalars_certified());
        assert!(!original.graph.call_site_scalars_certified());
        assert!(replacement
            .graph
            .query_ordered_call_site(0, || Ok::<_, ()>(()), || Ok(()))
            .unwrap()
            .is_none());

        let query =
            "MATCH (n) WHERE n.caller_class CONTAINS '__graphite_absent__' RETURN n.caller_class LIMIT 1";
        assert!(Executor::single("service", original.graph.clone())
            .execute(query, None)
            .unwrap()
            .rows
            .is_empty());
        assert!(matches!(
            Executor::single("service", replacement.graph.clone()).execute(query, None),
            Err(CypherError::Integrity { .. })
        ));

        for graph in [
            Arc::new(Graph::load(&path).unwrap()),
            original.graph.clone(),
        ] {
            // A proven-empty query can finish within a positive budget. Check
            // its entry checkpoint and use a full projection to exercise work.
            let scan = "MATCH (n:CallSite) RETURN n.caller_class, n.callee_class";
            for (text, limit) in [(query, 0), (scan, 16)] {
                let parent = CancelToken::child_with_limits(CancelToken::new(), 10_000, limit);
                let child = CancelToken::child_with_limits(parent, 10_000, 100_000);
                assert!(matches!(
                    Executor::single("service", graph.clone())
                        .with_cancel(child)
                        .execute(text, None),
                    Err(CypherError::BudgetExceeded(exceeded)) if exceeded == limit
                ));
            }
        }

        let cancelled = CancelToken::new();
        cancelled.cancel();
        assert_eq!(
            registry
                .prepare("service", &path, None, Some(&cancelled))
                .err(),
            Some(CypherError::Cancelled.to_string())
        );
        assert_eq!(
            registry.describe("service").unwrap().unwrap().generation,
            replacement.generation
        );
    }

    #[test]
    fn registration_does_not_validate_unread_records_but_queries_reject_used_bad_frames() {
        let Some((registry, path)) = fixture_registry() else {
            return;
        };
        use graphite_cypher::{engine::Executor, CypherError};
        use graphite_storage::node::TAG_RETURN_NODE;
        let original = Graph::load(&path).unwrap();
        let id = original.ids_by_tag(TAG_RETURN_NODE)[0];
        let offset = original.node_offset(id).unwrap();
        let copy = FixtureCopy::new(&path);
        // The return's method descriptor starts after the record header. Its
        // parameter count follows the class and name string IDs.
        copy.replace_u32(offset + 13, i32::MAX as u32);
        let cold = Arc::new(Graph::load(&copy.0).unwrap());
        let loaded = registry.load("service", &copy.0, None).unwrap();
        assert!(!loaded.graph.postings_retain_kind(TAG_RETURN_NODE));
        assert!(!loaded.graph.call_site_scalars_certified());
        let absent = "MATCH (n) WHERE n.caller_class CONTAINS '__graphite_absent__' RETURN n.caller_class LIMIT 1";
        let required = format!("MATCH (n) WHERE id(n) = {id} RETURN properties(n)");
        let control = Executor::single("service", Arc::new(original));
        assert!(control.execute(absent, None).unwrap().rows.is_empty());
        assert_eq!(control.execute(&required, None).unwrap().rows.len(), 1);
        let check = |graph| {
            let executor = Executor::single("service", graph);
            assert!(executor.execute(absent, None).unwrap().rows.is_empty());
            let error = executor.execute(&required, None).unwrap_err();
            assert!(
                matches!(&error, CypherError::Integrity { node: Some(node), .. } if *node == id)
            );
            error
        };
        assert_eq!(check(cold), check(loaded.graph.clone()));
    }

    #[test]
    fn query_sources_isolate_request_ids_and_preserve_sorted_snapshot_order() {
        let Some((registry, path)) = fixture_registry() else {
            return;
        };
        assert!(registry.acquire_all_sources().0.is_empty());
        registry.load("z", &path, None).unwrap();
        registry.load(" a ", &path, None).unwrap();
        let (first, _) = registry.acquire_all_sources();
        let (second, _) = registry.acquire_all_sources();
        assert_eq!(
            first.iter().map(|s| s.id.as_ref()).collect::<Vec<_>>(),
            vec!["a", "z"]
        );
        assert_eq!(registry.ids(), vec!["a".to_string(), "z".to_string()]);
        for (a, b) in first.iter().zip(&second) {
            assert_eq!(a.id, b.id);
            assert!(
                !Arc::ptr_eq(&a.id, &b.id),
                "Separate requests own separate ID counters"
            );
            assert!(Arc::ptr_eq(&a.graph, &b.graph));
            let served = registry.describe(&a.id).unwrap().unwrap();
            assert_eq!(served.id, a.id.as_ref());
            assert!(Arc::ptr_eq(&a.graph, &served.graph));
        }
        let ids = vec!["z".into(), " a ".into(), "z".into()];
        let leases = match registry.acquire_ids(&ids) {
            Ok(leases) => leases,
            Err(_) => panic!("Known IDs must be acquired"),
        };
        assert_eq!(
            leases.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            vec!["z", "a"]
        );
        // Existing field types remain usable without conversions by public callers.
        let _: &String = &leases[0].id;
        assert!(matches!(
            registry.acquire_ids(&["missing".into()]),
            Err(GraphAcquireError::NotLoaded(id)) if id == "missing"
        ));
        assert!(registry.acquire("missing").unwrap().is_none());
        assert!(registry.acquire("bad id").is_err());
        let cancel = graphite_cypher::engine::CancelToken::new();
        cancel.cancel();
        let executor = graphite_cypher::engine::Executor::new(second, true)
            .with_cancel(cancel)
            .with_compact()
            .with_probe();
        assert!(matches!(
            executor.execute("MATCH (n) RETURN n LIMIT 1", Some(1)),
            Err(graphite_cypher::CypherError::Cancelled)
        ));
    }

    #[test]
    fn compact_rows_share_their_request_source_id_without_sharing_across_requests() {
        use graphite_cypher::{engine::Executor, value::Value};

        let Some((registry, path)) = fixture_registry() else {
            return;
        };
        let served = registry.load("g", &path, None).unwrap();
        assert!(
            served.stats.call_sites >= 3,
            "Fixture needs three CallSites"
        );
        let (first, _) = registry.acquire_all_sources();
        let (second, _) = registry.acquire_all_sources();
        assert!(Arc::ptr_eq(&first[0].graph, &second[0].graph));
        assert!(!Arc::ptr_eq(&first[0].id, &second[0].id));
        let mut retained_ids = Vec::new();
        for sources in [first, second] {
            let source_id = sources[0].id.clone();
            let ex = Executor::new(sources, true).with_compact().with_probe();
            let result = ex
                .execute(
                    "MATCH (n:CallSiteNode) WHERE n.graphId = 'g' RETURN n.graphId AS graphId LIMIT 2",
                    Some(2),
                )
                .unwrap();
            assert_eq!(result.columns, vec!["graphId"]);
            assert!(result.more, "The third CallSite supplies the probe row");
            assert!(result.rows.is_empty());
            let compact = result
                .compact
                .as_ref()
                .expect("Compact projection required");
            assert_eq!(compact.values.len(), 2);
            assert_eq!(compact.graph_ids.len(), 2);
            for (values, provenance) in compact.values.iter().zip(&compact.graph_ids) {
                assert_eq!(values.len(), 1);
                let Value::Str(projected_id) = &values[0] else {
                    panic!("graphId must remain a string");
                };
                assert_eq!(projected_id.as_ref(), "g");
                assert_eq!(provenance.as_ref(), "g");
                assert!(Arc::ptr_eq(projected_id, &source_id));
                assert!(Arc::ptr_eq(provenance, &source_id));
            }
            retained_ids.push(compact.graph_ids[0].clone());
            drop(result);
            drop(ex);
            assert_eq!(source_id.as_ref(), "g");
        }
        assert_eq!(retained_ids[0], retained_ids[1]);
        assert!(!Arc::ptr_eq(&retained_ids[0], &retained_ids[1]));
    }

    #[test]
    fn shared_sources_keep_old_graphs_alive_across_reload_and_remove() {
        let Some((registry, path)) = fixture_registry() else {
            return;
        };
        let initial = registry.load("g", &path, None).unwrap();
        let generation = initial.generation;
        let old_graph = Arc::downgrade(&initial.graph);
        let old_lease = registry.query_graph("g").unwrap().unwrap();
        let old_metadata = old_lease.metadata.clone();
        assert!(Arc::ptr_eq(
            &old_metadata,
            &registry.query_graph("g").unwrap().unwrap().metadata
        ));
        assert!(old_metadata
            .annotations("absent", "member")
            .unwrap()
            .is_empty());
        let (sources, old_owners) = registry.acquire_all_sources();
        drop(initial);
        let replacement = registry.load("g", &path, None).unwrap();
        assert!(replacement.generation > generation);
        assert_eq!(old_lease.generation, generation);
        assert!(Arc::ptr_eq(&old_lease.graph, &sources[0].graph));
        assert!(!Arc::ptr_eq(&replacement.graph, &sources[0].graph));
        assert_eq!(
            registry.catalog_version().get("g"),
            Some(&replacement.generation)
        );
        let (fresh, fresh_owners) = registry.acquire_all_sources();
        let fresh_metadata = registry.query_graph("g").unwrap().unwrap().metadata;
        assert!(!Arc::ptr_eq(&fresh_metadata, &old_metadata));
        assert!(old_metadata
            .annotations("absent", "member")
            .unwrap()
            .is_empty());
        assert!(!Arc::ptr_eq(&fresh_owners[0], &old_owners[0]));
        assert!(Arc::ptr_eq(&old_lease.adjacency, &old_owners[0]));
        assert!(Arc::ptr_eq(&fresh[0].graph, &replacement.graph));
        assert_eq!(fresh[0].id.as_ref(), "g");
        assert_eq!(sources[0].id.as_ref(), "g");
        drop(old_lease);
        assert!(
            old_graph.upgrade().is_some(),
            "Source holds the retired graph"
        );
        drop(sources);
        drop(old_owners);
        assert!(
            old_graph.upgrade().is_some(),
            "metadata owner pins the retired graph"
        );
        drop(old_metadata);
        assert!(
            old_graph.upgrade().is_none(),
            "Retired graph releases with last source"
        );
        let removed = registry.take("g").unwrap().unwrap();
        assert!(registry.acquire_all_sources().0.is_empty());
        assert!(registry.acquire("g").unwrap().is_none());
        assert!(Arc::ptr_eq(&fresh[0].graph, &removed.graph));
        registry.restore(removed);
        assert!(!Arc::ptr_eq(
            &fresh_metadata,
            &registry.query_graph("g").unwrap().unwrap().metadata
        ));
        let (restored, restored_owners) = registry.acquire_all_sources();
        assert!(
            !Arc::ptr_eq(&restored_owners[0], &fresh_owners[0]),
            "restoring a public handle starts an empty proof"
        );
        assert_eq!(restored[0].id.as_ref(), "g");
        assert!(Arc::ptr_eq(&restored[0].graph, &fresh[0].graph));
        assert_eq!(
            registry.catalog_version().get("g"),
            Some(&replacement.generation)
        );
    }

    #[test]
    fn graph_ids_are_validated() {
        assert_eq!(validate_graph_id(" orders ").unwrap(), "orders");
        assert_eq!(validate_graph_id("a.b-c_1").unwrap(), "a.b-c_1");
        assert!(validate_graph_id("").is_err());
        assert!(validate_graph_id("-leading").is_err());
        assert!(validate_graph_id("has space").is_err());
        assert!(validate_graph_id(&"a".repeat(129)).is_err());
        assert_eq!(
            validate_graph_id("bad id").unwrap_err(),
            "Invalid graph id 'bad id'. Use 1-128 chars: letters, digits, dot, underscore, or dash."
        );
    }

    #[test]
    fn load_mode_parsing_matches_java_enum_errors() {
        assert_eq!(LoadMode::parse("mapped").unwrap(), LoadMode::Mapped);
        assert_eq!(
            LoadMode::parse("nope").unwrap_err(),
            "No enum constant io.johnsonlee.graphite.webgraph.GraphStore.LoadMode.NOPE"
        );
    }

    #[test]
    fn stats_add_componentwise() {
        let a = GraphStats {
            nodes: 1,
            edges: 2,
            methods: 3,
            call_sites: 4,
        };
        let b = GraphStats {
            nodes: 10,
            edges: 20,
            methods: 30,
            call_sites: 40,
        };
        assert_eq!(
            a.plus(b),
            GraphStats {
                nodes: 11,
                edges: 22,
                methods: 33,
                call_sites: 44
            }
        );
    }

    #[test]
    fn instant_formatting_trims_like_java() {
        use chrono::TimeZone;
        let t = chrono::Utc
            .with_ymd_and_hms(2026, 9, 9, 13, 25, 19)
            .unwrap();
        assert_eq!(format_instant(t), "2026-09-09T13:25:19Z");
        let t = t + chrono::Duration::milliseconds(123);
        assert_eq!(format_instant(t), "2026-09-09T13:25:19.123Z");
    }
}
