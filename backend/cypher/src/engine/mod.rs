//! Query executor over one or more persisted graphs.

pub mod fastpath;
pub mod hop;
mod id_candidate;
pub mod matching;
mod method_integrity;
mod method_source_guard;
mod node_integrity;
mod ordered_property;
pub mod partition;
pub mod pipeline;
mod procedure_calls;
mod property_matching;
mod property_updates;
pub mod props;
pub mod scan;
mod string_seed;
mod with_stream;

use crate::context::GraphContext;
use crate::value::{EdgeRef, MethodRef, NodeRef, SourceIdx, Value};
use crate::{CypherError, CypherResult};
use graphite_storage::{Graph, Node};
use indexmap::IndexMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

pub use node_integrity::CheckedAdjacency;
pub use pipeline::{QueryResult, Row, INTERNAL_PROVENANCE_KEY};

/// When set, index fast paths and scan pushdown are skipped and every query runs
/// through the general row-by-row pipeline. Exists so the gain from the query
/// strategy can be measured separately from the gain from the runtime.
pub fn optimizations_disabled() -> bool {
    static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DISABLED.get_or_init(|| std::env::var("GRAPHITE_NO_FASTPATH").is_ok())
}

/// One graph participating in a query.
#[derive(Clone)]
pub struct Source {
    pub id: Arc<str>,
    pub graph: Arc<Graph>,
}

/// Cooperative cancellation + deadline.
#[derive(Default)]
pub struct CancelToken {
    cancelled: AtomicBool,
    /// 0 = none; 1 = cancelled; 2 = timeout
    reason: AtomicU64,
    timeout_ms: AtomicU64,
    deadline: Option<Instant>,
    fixed_reads: AtomicU64,
    parent: Option<Arc<CancelToken>>,
    work: Option<WorkBudget>,
}

struct WorkBudget {
    limit: u64,
    consumed: AtomicU64,
}

impl CancelToken {
    pub fn new() -> Arc<CancelToken> {
        Arc::new(CancelToken::default())
    }
    pub fn with_timeout(ms: u64) -> Arc<CancelToken> {
        Arc::new(CancelToken {
            timeout_ms: AtomicU64::new(ms),
            deadline: Some(
                Instant::now()
                    .checked_add(std::time::Duration::from_millis(ms))
                    .unwrap_or_else(Instant::now),
            ),
            ..CancelToken::default()
        })
    }
    /// A bounded maintenance operation shares its caller's cancellation but starts
    /// its own deadline and work budget. Ordinary query tokens retain their existing
    /// deadline and have no new work limit.
    pub fn child_with_limits(
        parent: Arc<CancelToken>,
        ms: u64,
        work_limit: u64,
    ) -> Arc<CancelToken> {
        Arc::new(CancelToken {
            timeout_ms: AtomicU64::new(ms),
            deadline: Some(
                Instant::now()
                    .checked_add(std::time::Duration::from_millis(ms))
                    .unwrap_or_else(Instant::now),
            ),
            parent: Some(parent),
            work: Some(WorkBudget {
                limit: work_limit,
                consumed: AtomicU64::new(0),
            }),
            ..CancelToken::default()
        })
    }

    /// Check cancellation and deadlines without consuming legacy work units.
    pub fn integrity_checkpoint(&self) -> CypherResult<()> {
        if let Some(parent) = &self.parent {
            parent.integrity_checkpoint()?;
        }
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(self.error().unwrap_or(CypherError::Cancelled));
        }
        if let Some(deadline) = self.deadline {
            if Instant::now() >= deadline {
                self.timeout(self.timeout_ms.load(Ordering::Relaxed));
                return Err(self.error().unwrap());
            }
        }
        Ok(())
    }

    /// A signalled ancestor or child needs the full parent-first error check.
    fn cancellation_signalled(&self) -> bool {
        self.is_cancelled()
            || self
                .parent
                .as_ref()
                .is_some_and(|p| p.cancellation_signalled())
    }

    fn charge_work(&self) -> CypherResult<()> {
        if let Some(work) = &self.work {
            // Keep this compatible with toolchains predating AtomicU64::try_update.
            let mut consumed = work.consumed.load(Ordering::Relaxed);
            loop {
                let next = consumed
                    .checked_add(1)
                    .ok_or(CypherError::BudgetExceeded(work.limit))?;
                match work.consumed.compare_exchange_weak(
                    consumed,
                    next,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) if consumed < work.limit => break,
                    Ok(_) => return Err(CypherError::BudgetExceeded(work.limit)),
                    Err(observed) => consumed = observed,
                }
            }
        }
        Ok(())
    }

    /// Count evaluator/scan steps as well as explicit storage-validation checkpoints.
    /// Enabled only for bounded maintenance tokens; the normal query hot path keeps
    /// its existing periodic cancellation polling and has no new default limit.
    fn work_step(&self) -> CypherResult<()> {
        if self.work.is_some() {
            self.check_state()?;
            self.charge_work()?;
        }
        Ok(())
    }

    pub fn cancel(&self) {
        if self
            .reason
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }
    pub fn timeout(&self, ms: u64) {
        if self
            .reason
            .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.timeout_ms.store(ms, Ordering::SeqCst);
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    pub fn error(&self) -> Option<CypherError> {
        match self.reason.load(Ordering::SeqCst) {
            1 => Some(CypherError::Cancelled),
            2 => Some(CypherError::Timeout(self.timeout_ms.load(Ordering::SeqCst))),
            _ => None,
        }
    }
    #[inline]
    pub fn check(&self) -> CypherResult<()> {
        self.check_state()?;
        self.charge_work()
    }

    fn check_state(&self) -> CypherResult<()> {
        if let Some(parent) = &self.parent {
            parent.check()?;
        }
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(self.error().unwrap_or(CypherError::Cancelled));
        }
        if let Some(d) = self.deadline {
            if Instant::now() >= d {
                self.timeout(self.timeout_ms.load(Ordering::Relaxed));
                return Err(self.error().unwrap());
            }
        }
        Ok(())
    }
}

/// Source of executor epochs; see `Executor::node`.
static EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct Executor {
    dialect: crate::CypherDialect,
    pub procedures: Option<Arc<crate::procedures::ProcedureRegistry>>,
    pub property_graph: Option<Arc<crate::property_graph::PropertyGraph>>,
    temporal_clock: chrono::DateTime<chrono::Utc>,
    pub sources: Vec<Source>,
    adjacency: Vec<Arc<CheckedAdjacency>>,
    /// Cross-graph (qualified) mode.
    pub cross: bool,
    pub params: IndexMap<String, Value>,
    pub cancel: Arc<CancelToken>,
    /// Kotlin `graphSourceScopeApplied`: sources were explicitly selected (affects nothing observable but kept).
    pub scoped: bool,
    /// Whether a result may come back as `QueryResult::compact` instead of rows. Off by
    /// default; only a consumer that reads the compact form asks for it.
    pub compact: bool,
    /// Probe one row past every trailing literal LIMIT; see `QueryResult::more`.
    pub probe: bool,
    /// Run aggregations once per partition of nodes their expressions cannot tell
    /// apart (see `partition`). On by default; off, every match is a row per node.
    pub partition: bool,
    /// Distinguishes this executor's cached node decodes from any earlier executor's
    /// on the same thread. Monotonic, so it never repeats the way an address can.
    epoch: u64,
    poll: AtomicU64,
    /// First checked-access error observed through an infallible property/rendering API.
    /// It must be propagated before any successful result is published.
    access_failure: std::sync::Mutex<Option<CypherError>>,
    /// Set when a segment's `max_rows` window, not the query's own LIMIT, cut its rows and
    /// the probe found a row past it; see `Executor::window_cut`.
    window_cut: std::sync::atomic::AtomicBool,
    /// Set while a branch of a deduplicating UNION runs with a DISTINCT the engine added;
    /// see `GraphContext::first_occurrence_distinct`.
    pub(crate) first_occurrence_distinct: std::sync::atomic::AtomicBool,
}

impl Executor {
    /// Select the query compatibility mode explicitly. The default is Graphite.
    pub fn with_dialect(mut self, dialect: crate::CypherDialect) -> Self {
        self.dialect = dialect;
        self
    }
    pub fn with_procedures(
        mut self,
        procedures: Arc<crate::procedures::ProcedureRegistry>,
    ) -> Self {
        self.procedures = Some(procedures);
        self
    }
    /// Opt into a mutable property store; ordinary program graph executors stay immutable.
    pub fn property_graph(graph: Arc<crate::property_graph::PropertyGraph>) -> Self {
        let mut ex = Self::new(Vec::new(), false);
        ex.property_graph = Some(graph);
        ex
    }
    pub fn single(id: impl Into<Arc<str>>, graph: Arc<Graph>) -> Executor {
        Executor::new(
            vec![Source {
                id: id.into(),
                graph,
            }],
            false,
        )
    }

    pub fn new(sources: Vec<Source>, cross: bool) -> Executor {
        Executor {
            dialect: crate::CypherDialect::default(),
            property_graph: None,
            temporal_clock: chrono::Utc::now(),
            procedures: None,
            sources,
            adjacency: Vec::new(),
            cross,
            params: IndexMap::new(),
            cancel: CancelToken::new(),
            scoped: false,
            compact: false,
            probe: false,
            partition: true,
            epoch: EPOCH.fetch_add(1, Ordering::Relaxed),
            poll: AtomicU64::new(0),
            access_failure: std::sync::Mutex::new(None),
            window_cut: std::sync::atomic::AtomicBool::new(false),
            first_occurrence_distinct: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Records that this query needed `g`'s declared table and the table is unreadable. Called
    /// after an access that read the state, so this never reads it for a graph left unread.
    pub(super) fn note_declared_failure(&self, g: &Graph) {
        if let Some(error) = g.declared_types_failure() {
            self.note_access_failure(CypherError::runtime(format!(
                "declared types unreadable: {error}"
            )));
        }
    }

    /// Notes a result value whose rendering will read a declared table that cannot be read:
    /// a field, parameter or return node, or a method, of such a graph, at any nesting.
    pub(super) fn note_declared_result_value(&self, value: &Value) {
        if self.property_graph.is_some() {
            return;
        }
        // Rendering such a value reads the table, so reading the state here, for exactly these
        // values, costs nothing the caller would not pay; any other value leaves it unread.
        match value {
            Value::Node(node) => {
                let g = self.graph(node.source);
                if g.node_tag(node.id).is_some_and(|tag| {
                    matches!(
                        tag,
                        graphite_storage::node::TAG_FIELD_NODE
                            | graphite_storage::node::TAG_PARAMETER_NODE
                            | graphite_storage::node::TAG_RETURN_NODE
                    )
                }) && g.declared_types_error().is_some()
                {
                    self.note_declared_failure(g);
                }
            }
            Value::Method(method) => {
                let g = self.graph(method.source);
                if g.declared_types_error().is_some() {
                    self.note_declared_failure(g);
                }
            }
            Value::List(items) => items
                .iter()
                .for_each(|item| self.note_declared_result_value(item)),
            Value::Map(map) => map
                .values()
                .for_each(|item| self.note_declared_result_value(item)),
            _ => {}
        }
    }

    /// `g`'s declared table for an access this query makes.
    pub(super) fn declared<'a>(
        &self,
        g: &'a Graph,
    ) -> Option<&'a graphite_storage::types::DeclaredTypes> {
        let table = g.declared_types();
        if table.is_none() {
            self.note_declared_failure(g);
        }
        table
    }

    /// Whether `tag`'s nodes carry declarations in `g`; a declaration-bearing tag whose table
    /// cannot be read is a failed access, any other tag never touches the table.
    pub(super) fn declared_tag_available(&self, g: &Graph, tag: u8) -> bool {
        let available = props::has_declared_types_for_tag(g, tag);
        if !available
            && matches!(
                tag,
                graphite_storage::node::TAG_FIELD_NODE
                    | graphite_storage::node::TAG_PARAMETER_NODE
                    | graphite_storage::node::TAG_RETURN_NODE
            )
        {
            self.note_declared_failure(g);
        }
        available
    }

    pub(super) fn declared_node_type_present(
        &self,
        g: &Graph,
        node: &graphite_storage::node::Node,
    ) -> bool {
        let present = props::has_declared_node_type(g, node);
        if !present && props::declaration_bearing(node) {
            self.note_declared_failure(g);
        }
        present
    }

    pub fn with_params(mut self, params: IndexMap<String, Value>) -> Self {
        self.params = params;
        self
    }

    /// Attach registered generation owners in source order. Mismatches leave a
    /// source on the ordinary checked path.
    pub fn with_checked_adjacency(mut self, owners: Vec<Arc<CheckedAdjacency>>) -> Self {
        self.adjacency = owners;
        self
    }

    pub fn with_cancel(mut self, cancel: Arc<CancelToken>) -> Self {
        self.cancel = cancel;
        self
    }

    /// Allow the compact result form; see `QueryResult::compact`.
    pub fn with_compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Evaluate every match as its own row, never per partition. Exists so the gain
    /// from partitioning can be measured, and its exactness checked, against the
    /// row-per-node pipeline.
    pub fn without_partitioning(mut self) -> Self {
        self.partition = false;
        self
    }

    /// Whether a query this executor ran with a `max_rows` window had a row past that window
    /// that its own LIMIT did not exclude: the next page of the same query exists. Read with
    /// the probe (`with_probe`), which supplies the one row past the window; `QueryResult::more`
    /// alone also reports a row past the query's own LIMIT, which is no page.
    pub fn window_cut(&self) -> bool {
        self.window_cut.load(Ordering::Relaxed)
    }

    /// Report whether more rows exist beyond a LIMIT (`QueryResult::more`), at the cost
    /// of matching one row past every trailing literal limit.
    pub fn with_probe(mut self) -> Self {
        self.probe = true;
        self
    }

    #[inline]
    pub fn graph(&self, source: SourceIdx) -> &Graph {
        &self.sources[source as usize].graph
    }

    /// Decode a node with a one-entry cache: a projection reads several properties of
    /// the same node in a row, and decoding it once per property was most of the cost
    /// of a wide `RETURN`.
    ///
    /// The cache is per thread, not per executor. Row production is serial on one
    /// thread, and the planners on the other threads never read node properties, so a
    /// shared slot behind a mutex bought nothing and cost two lock round trips per
    /// property read. The executor's epoch is part of the key so a slot left behind by
    /// an earlier query on this thread can never answer for a different executor --
    /// an address could be reused by a later executor over a reloaded graph, an epoch
    /// cannot.
    pub fn node(&self, r: NodeRef) -> Option<Arc<Node>> {
        thread_local! {
            static NODE: std::cell::RefCell<Option<(u64, NodeRef, Arc<Node>)>> =
                const { std::cell::RefCell::new(None) };
        }
        let me = self.epoch;
        if let Some(hit) = NODE.with(|c| {
            c.borrow()
                .as_ref()
                .filter(|(owner, k, _)| *owner == me && *k == r)
                .map(|(_, _, n)| n.clone())
        }) {
            return Some(hit);
        }
        let node = match self.checked_legacy_node(r) {
            Ok(Some(node)) => node,
            Ok(None) => {
                self.note_access_failure(CypherError::Integrity {
                    graph: self
                        .sources
                        .get(r.source as usize)
                        .map_or_else(|| format!("source:{}", r.source), |s| s.id.to_string()),
                    node: Some(r.id),
                    reason: "explicit node reference has no record".into(),
                });
                return None;
            }
            Err(error) => {
                self.note_access_failure(error);
                return None;
            }
        };
        let n = Arc::new(node);
        NODE.with(|c| *c.borrow_mut() = Some((me, r, n.clone())));
        Some(n)
    }

    fn validated_ordered_call_site<'g>(
        &self,
        graph: &'g Graph,
        property: usize,
        poll: impl FnMut() -> CypherResult<()>,
    ) -> CypherResult<Option<&'g graphite_storage::callsite_index::CallSiteStringIndex>> {
        let integrity = || self.cancel.integrity_checkpoint();
        if self.has_work_budget() {
            graph.query_ordered_call_site(property, poll, integrity)
        } else {
            graph.coordinated_query_ordered_call_site(property, poll, integrity)
        }
    }

    /// Changing checkpoint counts would change a work budget, including an inherited one.
    fn has_work_budget(&self) -> bool {
        let mut token = Some(self.cancel.as_ref());
        while let Some(current) = token {
            if current.work.is_some() {
                return true;
            }
            token = current.parent.as_deref();
        }
        false
    }

    /// Poll cancellation every 1024 calls.
    #[inline]
    pub fn tick(&self) -> CypherResult<()> {
        self.cancel.work_step()?;
        let c = self.poll.fetch_add(1, Ordering::Relaxed);
        if c & 1023 == 0 {
            self.cancel.check()
        } else {
            Ok(())
        }
    }

    pub fn element_id(&self, n: NodeRef) -> String {
        if self.cross {
            format!("{}:{}", self.sources[n.source as usize].id, n.id)
        } else {
            n.id.to_string()
        }
    }

    pub fn graph_id_opt(&self, source: SourceIdx) -> Option<&str> {
        if self.cross {
            Some(&self.sources[source as usize].id)
        } else {
            None
        }
    }

    /// Read a property after the explicit reference has proved its complete frame.
    fn framed_node_property(&self, node: NodeRef, key: &str, tag: u8) -> Value {
        let identity = key == "id"
            || (self.cross
                && matches!(
                    key,
                    props::GRAPH_ID_PROPERTY
                        | props::ELEMENT_ID_PROPERTY
                        | props::QUALIFIED_ID_PROPERTY
                ));
        if identity {
            return match key {
                "id" => Value::Int(i64::from(node.id)),
                props::GRAPH_ID_PROPERTY => Value::str(self.graph_id(node.source)),
                _ => Value::str(self.element_id(node)),
            };
        }
        if !props::property_may_exist(tag, key, self.cross) {
            return Value::Null;
        }
        if tag == graphite_storage::node::TAG_ANNOTATION_NODE
            && !matches!(key, "name" | "class" | "member" | "values")
        {
            let strings = self.graph(node.source).strings();
            match strings.try_canonical_dictionary(|| self.cancel.integrity_checkpoint()) {
                Ok(true) if strings.index_of(key).is_none() => {
                    return if key == "type" {
                        Value::str(graphite_storage::node::tag_type_name(tag))
                    } else {
                        Value::Null
                    };
                }
                Err(error) => {
                    self.note_access_failure(error);
                    return Value::Null;
                }
                _ => {}
            }
        }
        if key == "value" {
            if let Some(value) = self.graph(node.source).int_constant_value(node.id) {
                return Value::Int(i64::from(value));
            }
        }
        if matches!(
            key,
            "caller_class" | "caller_name" | "callee_class" | "callee_name"
        ) {
            let graph = self.graph(node.source);
            if let Some(fields) = graph.call_site_scalar_strings(node.id) {
                let id = match key {
                    "caller_class" => fields.caller_class,
                    "caller_name" => fields.caller_name,
                    "callee_class" => fields.callee_class,
                    _ => fields.callee_name,
                };
                if let Err(error) = self.check_selected_string(node, id) {
                    self.note_access_failure(error);
                    return Value::Null;
                }
                return Value::str(graph.str(id));
            }
        }
        match self.selected_node(node, key) {
            Some(n) => {
                let g = self.graph(node.source);
                let value = props::node_property(g, &n, key);
                if matches!(key, "generic_type" | "type_info") && props::declaration_bearing(&n) {
                    self.note_declared_failure(g);
                }
                value
            }
            None => Value::Null,
        }
    }
}

impl GraphContext for Executor {
    fn validate_value_access(&self, value: &Value) -> CypherResult<()> {
        self.check_value_nodes(value, false)
    }
    fn pattern_rows(
        &self,
        pattern: &crate::ast::Pattern,
        row: &IndexMap<String, Value>,
    ) -> CypherResult<Vec<IndexMap<String, Value>>> {
        let ev = crate::eval::Evaluator::new(self, &self.params);
        let matcher = matching::Matcher { ex: self, ev: &ev };
        let mut rows = Vec::new();
        matcher.match_patterns(row, std::slice::from_ref(pattern), &mut |row| {
            rows.push(row);
            Ok(true)
        })?;
        Ok(rows)
    }
    fn subquery_rows(
        &self,
        clauses: &[crate::ast::Clause],
        row: &IndexMap<String, Value>,
    ) -> CypherResult<Vec<IndexMap<String, Value>>> {
        Ok(self.execute_correlated(clauses, row)?.rows)
    }
    fn pattern_exists(
        &self,
        pattern: &crate::ast::Pattern,
        row: &IndexMap<String, Value>,
    ) -> CypherResult<bool> {
        let ev = crate::eval::Evaluator::new(self, &self.params);
        let matcher = matching::Matcher { ex: self, ev: &ev };
        let mut exists = false;
        matcher.match_patterns(row, std::slice::from_ref(pattern), &mut |_| {
            exists = true;
            Ok(false)
        })?;
        Ok(exists)
    }
    fn dialect(&self) -> crate::CypherDialect {
        self.dialect
    }
    fn property_graph(&self) -> Option<&crate::property_graph::PropertyGraph> {
        self.property_graph.as_deref()
    }
    fn temporal_clock(&self) -> chrono::DateTime<chrono::Utc> {
        self.temporal_clock
    }
    fn source_count(&self) -> usize {
        if self.property_graph.is_some() {
            1
        } else {
            self.sources.len()
        }
    }
    fn is_cross_graph(&self) -> bool {
        self.cross
    }
    fn graph_id(&self, source: SourceIdx) -> &str {
        if self.property_graph.is_some() {
            "property"
        } else {
            &self.sources[source as usize].id
        }
    }
    fn node_property(&self, node: NodeRef, key: &str) -> Value {
        if let Some(graph) = &self.property_graph {
            return graph
                .node(node.id)
                .and_then(|n| n.properties.get(key).cloned())
                .unwrap_or(Value::Null);
        }
        let Some(tag) = self.kind_for_access(node) else {
            return Value::Null;
        };
        self.framed_node_property(node, key, tag)
    }

    fn try_bound_node_property(&self, node: NodeRef, key: &str) -> Option<CypherResult<Value>> {
        if self.property_graph.is_some() || !self.can_poll_fixed_reads() {
            return None;
        }
        Some(
            self.reference_kind(node)
                .map(|tag| self.framed_node_property(node, key, tag)),
        )
    }
    fn node_properties(&self, node: NodeRef) -> IndexMap<String, Value> {
        if let Some(graph) = &self.property_graph {
            return graph
                .node(node.id)
                .map(|n| n.properties)
                .unwrap_or_default();
        }
        let mut m = match self.node(node) {
            Some(n) => {
                let g = self.graph(node.source);
                let m = props::node_properties(g, &n);
                if props::declaration_bearing(&n) {
                    self.note_declared_failure(g);
                }
                m
            }
            None => return IndexMap::new(),
        };
        if self.cross {
            m.insert(
                props::GRAPH_ID_PROPERTY.into(),
                Value::str(self.graph_id(node.source)),
            );
            let eid = self.element_id(node);
            m.insert(props::ELEMENT_ID_PROPERTY.into(), Value::str(eid.clone()));
            m.insert(props::QUALIFIED_ID_PROPERTY.into(), Value::str(eid));
        }
        m
    }
    fn node_property_is_null(&self, node: NodeRef, key: &str) -> bool {
        if self.property_graph.is_some() {
            return self.node_property(node, key).is_null();
        }
        if matches!(key, "generic_type" | "type_info") {
            let Some(tag) = self.kind_for_access(node) else {
                return true;
            };
            if !props::property_may_exist(tag, key, self.cross) {
                return true;
            }
            return self.selected_node(node, key).is_none_or(|n| {
                let g = self.graph(node.source);
                let null = props::node_property_is_null(g, &n, key);
                if props::declaration_bearing(&n) {
                    self.note_declared_failure(g);
                }
                null
            });
        }
        self.node_property(node, key).is_null()
    }
    fn node_keys(&self, node: NodeRef) -> Vec<String> {
        if let Some(graph) = &self.property_graph {
            return graph
                .node(node.id)
                .map(|n| n.properties.into_keys().collect())
                .unwrap_or_default();
        }
        let record = match self.framed_for_access(node).and_then(|record| {
            props::check_keys(self, node, &record)?;
            Ok(record)
        }) {
            Ok(record) => record,
            Err(error) => {
                self.note_access_failure(error);
                return Vec::new();
            }
        };
        let g = self.graph(node.source);
        let mut keys = props::node_keys(g, &record);
        if props::declaration_bearing(&record) {
            self.note_declared_failure(g);
        }
        if self.cross {
            keys.extend(
                [
                    props::GRAPH_ID_PROPERTY,
                    props::ELEMENT_ID_PROPERTY,
                    props::QUALIFIED_ID_PROPERTY,
                ]
                .map(str::to_owned),
            );
        }
        keys
    }
    fn node_result_properties(&self, node: NodeRef) -> IndexMap<String, Value> {
        if let Some(graph) = &self.property_graph {
            return graph
                .node(node.id)
                .map(|n| n.properties)
                .unwrap_or_default();
        }
        let mut m = self.node_display_properties(node);
        m.retain(|_, v| !v.is_null());
        m
    }
    fn node_display_properties(&self, node: NodeRef) -> IndexMap<String, Value> {
        if let Some(graph) = &self.property_graph {
            return graph
                .node(node.id)
                .map(|n| n.properties)
                .unwrap_or_default();
        }
        let mut m = match self.node(node) {
            Some(n) => {
                let g = self.graph(node.source);
                let m = props::node_display_properties(g, &n);
                if props::declaration_bearing(&n) {
                    self.note_declared_failure(g);
                }
                m
            }
            None => return IndexMap::new(),
        };
        if self.cross {
            m.insert(
                props::GRAPH_ID_PROPERTY.into(),
                Value::str(self.graph_id(node.source)),
            );
            let eid = self.element_id(node);
            m.insert(props::ELEMENT_ID_PROPERTY.into(), Value::str(eid.clone()));
            m.insert(props::QUALIFIED_ID_PROPERTY.into(), Value::str(eid));
        }
        m
    }
    fn edge_comparison(&self, rel: EdgeRef) -> Option<(String, u32)> {
        if rel.property_id.is_some() {
            return None;
        }
        self.graph(rel.source)
            .comparison(&rel.edge)
            .map(|c| (c.op.name().into(), c.comparand))
    }
    fn node_labels(&self, node: NodeRef) -> Vec<&'static str> {
        if self.property_graph.is_some() {
            return Vec::new();
        }
        match self.kind_for_access(node) {
            Some(tag) => props::node_labels(tag),
            None => Vec::new(),
        }
    }
    fn node_type_name(&self, node: NodeRef) -> &'static str {
        if self.property_graph.is_some() {
            return "Node";
        }
        match self.kind_for_access(node) {
            Some(tag) => graphite_storage::node::tag_type_name(tag),
            None => "Node",
        }
    }
    fn rel_property(&self, rel: EdgeRef, key: &str) -> Value {
        if let (Some(graph), Some(id)) = (&self.property_graph, rel.property_id) {
            return graph
                .relationship(u64::from(id.get()))
                .and_then(|r| r.properties.get(key).cloned())
                .unwrap_or(Value::Null);
        }
        props::rel_property(rel, key, self.graph_id_opt(rel.source))
    }
    fn rel_type(&self, rel: EdgeRef) -> &'static str {
        rel.edge.rel_type()
    }
    fn method_property(&self, m: MethodRef, key: &str) -> Value {
        if !self.method_readable(m, self.method_property_read(m, key)) {
            return Value::Null;
        }
        let g = self.graph(m.source);
        match g.methods().get(m.index as usize) {
            Some(md) => {
                let value = props::method_property(g, md, key, self.graph_id_opt(m.source));
                if props::GENERIC_METHOD_KEYS.contains(&key) {
                    self.note_declared_failure(g);
                }
                value
            }
            None => Value::Null,
        }
    }
    fn method_properties(&self, m: MethodRef) -> IndexMap<String, Value> {
        if !self.method_readable(m, method_integrity::MethodRead::All) {
            return IndexMap::new();
        }
        let g = self.graph(m.source);
        match g.methods().get(m.index as usize) {
            Some(md) => {
                let m = props::method_properties(g, md, self.graph_id_opt(m.source));
                self.note_declared_failure(g);
                m
            }
            None => IndexMap::new(),
        }
    }
    fn method_property_is_null(&self, method: MethodRef, key: &str) -> bool {
        if !self.method_readable(method, self.method_property_read(method, key)) {
            return true;
        }
        let g = self.graph(method.source);
        g.methods().get(method.index as usize).is_none_or(|md| {
            let null = props::method_property_is_null(g, md, key, self.graph_id_opt(method.source));
            if props::GENERIC_METHOD_KEYS.contains(&key) {
                self.note_declared_failure(g);
            }
            null
        })
    }
    fn method_signature(&self, m: MethodRef) -> String {
        if !self.method_readable(m, method_integrity::MethodRead::Signature) {
            return String::new();
        }
        let g = self.graph(m.source);
        g.methods()
            .get(m.index as usize)
            .map(|md| md.signature(g.strings()))
            .unwrap_or_default()
    }
    fn method_identity(&self, m: MethodRef) -> String {
        if !self.method_readable(m, method_integrity::MethodRead::All) {
            return String::new();
        }
        let g = self.graph(m.source);
        g.methods()
            .get(m.index as usize)
            .map(|md| md.identity(g.strings()))
            .unwrap_or_default()
    }
    fn analysis_status(&self, value: &Value) -> CypherResult<Value> {
        let status = match value {
            Value::Method(m) => {
                let g = self.graph(m.source);
                match g.methods().get(m.index as usize) {
                    Some(md) => g.analysis_status(md),
                    None => Ok(None),
                }
            }
            Value::Node(n) => {
                let g = self.graph(n.source);
                // This query function consumes the callee identity, not the
                // caller or argument references. The completeness reader owns
                // identity validation, and reads no identity without evidence.
                match self.framed_for_access(*n)?.kind {
                    graphite_storage::NodeKind::CallSite { callee, .. } => {
                        g.analysis_status(&callee)
                    }
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        };
        status
            .map(|s| s.map(Value::str).unwrap_or(Value::Null))
            .map_err(|e| CypherError::Integrity {
                graph: match value {
                    Value::Node(n) => self.sources[n.source as usize].id.to_string(),
                    Value::Method(m) => self.sources[m.source as usize].id.to_string(),
                    _ => String::new(),
                },
                node: None,
                reason: format!("graph.completeness: {e}"),
            })
    }
    fn first_occurrence_distinct(&self) -> bool {
        self.first_occurrence_distinct.load(Ordering::Relaxed)
    }
    fn dispatch_gap(&self, value: &Value) -> CypherResult<Value> {
        let Value::Node(n) = value else {
            return Ok(Value::Null);
        };
        self.graph(n.source)
            .dispatch_gap(n.id)
            .map(|gap| gap.map(Value::str).unwrap_or(Value::Null))
            .map_err(|e| CypherError::Other(format!("graph.completeness: {e}")))
    }
    fn check_cancelled(&self) -> CypherResult<()> {
        self.tick()
    }
}

#[cfg(test)]
mod int_constant_tests;

#[cfg(test)]
mod call_site_scalar_tests;

#[cfg(test)]
mod declared_access_tests;

#[cfg(test)]
mod maintenance_budget_tests;

#[cfg(test)]
mod property_graph_tests;

#[cfg(test)]
mod legacy_fixture;

#[cfg(test)]
mod used_dependencies_tests;
