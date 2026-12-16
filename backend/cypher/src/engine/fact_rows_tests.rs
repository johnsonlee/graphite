//! `facts(namespace, name, version)` over graphs another writer saved. The directories under
//! `backend/storage/fixtures/facts-graph*` are written by the JVM writer (its
//! `FactGraphFixtureTest` holds them to what it saves): `acme.http:request@1` claimed complete
//! with two records, `probe:dependency@1` of unknown coverage without any,
//! `probe:complete-empty@1` claimed complete without any, and no `probe:absent@1`.
//! `facts-graph-other` holds the same request definition over another definition of the
//! dependency. Every expectation here is written out by hand.
use super::*;

fn fixture(name: &str) -> Arc<Graph> {
    let dir = format!("{}/../storage/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    Arc::new(Graph::load(std::path::Path::new(&dir)).unwrap())
}

fn executor(sources: &[(&str, &Arc<Graph>)]) -> Executor {
    Executor::new(
        sources
            .iter()
            .map(|(id, graph)| Source {
                id: Arc::from(*id),
                graph: (*graph).clone(),
            })
            .collect(),
        sources.len() > 1,
    )
}

/// A value as text, with a node as the graph it belongs to and its id.
fn show(ex: &Executor, value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(v) => v.to_string(),
        Value::Int(v) => v.to_string(),
        Value::Float(v) => format!("{v:?}"),
        Value::Float32(v) => format!("{v:?}f"),
        Value::Str(v) => format!("'{v}'"),
        Value::List(values) => format!(
            "[{}]",
            values
                .iter()
                .map(|v| show(ex, v))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Map(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(key, v)| format!("{key}: {}", show(ex, v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Node(node) => format!("node({}#{})", ex.sources[node.source as usize].id, node.id),
        other => format!("{other:?}"),
    }
}

/// The rows of a query, each as its visible columns in order.
fn rows(ex: &Executor, query: &str) -> Vec<String> {
    ex.execute(query, None)
        .unwrap_or_else(|e| panic!("{query}: {e}"))
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .filter(|(key, _)| !key.starts_with('\u{0}'))
                .map(|(key, value)| format!("{key}={}", show(ex, value)))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

fn refused(ex: &Executor, query: &str) -> String {
    ex.execute(query, None)
        .err()
        .unwrap_or_else(|| panic!("{query} was answered"))
        .to_string()
}

const STATES: &str = "AS g RETURN g.graphId AS graph, g.coverage AS coverage, size(g.records) AS n";

/// `graphite:method-declaration@1` is defined and read by a pattern. Asking `facts()` for it is
/// an error that says so, in one graph and across graphs, never the `ABSENT` an identity
/// nothing defines gets; and the pattern lists the declaration's properties in the definition's
/// projected order.
#[test]
fn a_definition_read_by_a_pattern_is_unavailable_through_facts_and_says_so() {
    let graph = fixture("importer-graph");
    let unavailable =
        "graphite:method-declaration@1 is not available through facts(): its records \
                       are read one at a time by a pattern (MATCH (m:Method))";
    let call = "UNWIND facts('graphite', 'method-declaration', 1) AS g RETURN g";
    for ex in [
        executor(&[("g", &graph)]),
        executor(&[("a", &graph), ("b", &graph)]),
    ] {
        let said = refused(&ex, call);
        assert!(said.contains(unavailable), "{said}");
    }
    let one = executor(&[("g", &graph)]);
    // Another version, and a name nothing defines, are identities the graph does not hold.
    for identity in [
        "'graphite', 'method-declaration', 2",
        "'graphite', 'method-declarations', 1",
    ] {
        assert_eq!(
            rows(&one, &format!("UNWIND facts({identity}) {STATES}")),
            ["graph='g' coverage='ABSENT' n=0"]
        );
    }
    // The pattern reads them: every declaration lists the definition's projected properties,
    // the declaration's own first, in the stated order. This graph has no declared-type table.
    let own = &super::props::METHOD_KEYS
        [..super::props::METHOD_KEYS.len() - super::props::GENERIC_METHOD_KEYS.len()];
    let listed = format!(
        "keys=[{}]",
        own.iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let keys = rows(&one, "MATCH (m:Method) RETURN DISTINCT keys(m) AS keys");
    assert_eq!(keys, [listed]);
    assert_eq!(
        own,
        [
            "signature",
            "class",
            "name",
            "parameter_types",
            "return_type"
        ]
    );
}

#[test]
fn an_empty_answer_is_one_of_three_states_per_selected_graph() {
    let graph = fixture("facts-graph");
    let one = executor(&[("g", &graph)]);
    let state = |identity: &str| rows(&one, &format!("UNWIND facts({identity}) {STATES}"));
    assert_eq!(
        state("'probe', 'complete-empty', 1"),
        ["graph='g' coverage='COMPLETE' n=0"]
    );
    assert_eq!(
        state("'probe', 'dependency', 1"),
        ["graph='g' coverage='UNKNOWN' n=0"]
    );
    assert_eq!(
        state("'probe', 'absent', 1"),
        ["graph='g' coverage='ABSENT' n=0"]
    );
    assert_eq!(
        state("'acme.http', 'request', 1"),
        ["graph='g' coverage='COMPLETE' n=2"]
    );
    // Another version of a name the graph holds is another definition.
    assert_eq!(
        state("'acme.http', 'request', 2"),
        ["graph='g' coverage='ABSENT' n=0"]
    );
    // The enum declarations are a definition every graph holds, and no graph claims them complete.
    assert_eq!(
        state("'graphite', 'enum-declaration', 1"),
        ["graph='g' coverage='UNKNOWN' n=2"]
    );
    // The whole map of an absent definition: the three keys, and an empty list.
    assert_eq!(
        rows(&one, "RETURN facts('probe', 'absent', 1) AS f"),
        ["f=[{graphId: 'g', coverage: 'ABSENT', records: []}]"]
    );
    // One map per selected graph, in the order the graphs were selected, record or no record;
    // the graphs that establish "none" are selected by the state with the operators a query has.
    let two = executor(&[("z", &graph), ("a", &graph)]);
    assert_eq!(
        rows(
            &two,
            &format!("UNWIND facts('probe', 'complete-empty', 1) {STATES}")
        ),
        [
            "graph='z' coverage='COMPLETE' n=0",
            "graph='a' coverage='COMPLETE' n=0"
        ]
    );
    assert_eq!(
        rows(
            &two,
            "UNWIND facts('probe', 'dependency', 1) AS g WITH g \
             WHERE g.coverage = 'COMPLETE' AND size(g.records) = 0 RETURN g.graphId AS graph"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn records_keep_their_values_presence_and_order() {
    let graph = fixture("facts-graph");
    let one = executor(&[("g", &graph)]);
    assert_eq!(
        rows(
            &one,
            "UNWIND facts('acme.http', 'request', 1) AS g UNWIND g.records AS r \
             RETURN r.verb AS verb, keys(r) AS keys, r.bytes AS bytes, r.method AS method, \
             r.bindings AS bindings"
        ),
        [
            "verb='POST' keys=['site', 'verb', 'status', 'bytes', 'method', 'bindings'] \
             bytes=9007199254740993 method={enumClass: 'shop.Method', enumName: 'applePay'} \
             bindings=[{slot: 0, value: node(g#2)}, {slot: 1, value: node(g#2)}]",
            // status is a key that holds null; bytes and method are no keys; bindings is empty.
            "verb='GET' keys=['site', 'verb', 'status', 'bindings'] bytes=null method=null \
             bindings=[]",
        ]
    );
    assert_eq!(
        rows(
            &one,
            "UNWIND facts('graphite', 'enum-declaration', 1) AS g UNWIND g.records AS r \
             RETURN r.class AS class, r.name AS name, r.values AS values ORDER BY name"
        ),
        [
            "class='shop.Method' name='applePay' values=[1]",
            "class='shop.Method' name='card' values=[]"
        ]
    );
}

#[test]
fn a_node_reference_joins_the_node_of_its_own_graph_only() {
    let graph = fixture("facts-graph");
    let join = "UNWIND facts('acme.http', 'request', 1) AS g UNWIND g.records AS r \
                MATCH (n:IntConstant) WHERE n = r.site \
                RETURN g.graphId AS graph, n.graphId AS owner, r.verb AS verb, n.value AS value \
                ORDER BY graph, verb";
    // One graph registered twice: two records and two nodes in each make four joins, not eight.
    let two = executor(&[("a", &graph), ("b", &graph)]);
    assert_eq!(
        rows(&two, join),
        [
            "graph='a' owner='a' verb='GET' value=8",
            "graph='a' owner='a' verb='POST' value=7",
            "graph='b' owner='b' verb='GET' value=8",
            "graph='b' owner='b' verb='POST' value=7",
        ]
    );
    let one = executor(&[("g", &graph)]);
    assert_eq!(
        rows(
            &one,
            "UNWIND facts('acme.http', 'request', 1) AS g UNWIND g.records AS r \
             MATCH (n:IntConstant) WHERE id(n) = id(r.site) \
             RETURN r.verb AS verb, n.value AS value ORDER BY verb"
        ),
        ["verb='GET' value=8", "verb='POST' value=7"]
    );
}

/// `facts-graph-references` is an inventory of contract version 2 the JVM writer saved:
/// `shop:order@1` keyed by (`region`, `site`) with the orders (`eu`, node 1) and (`us`, node 2),
/// and `shop:shipment@1`, whose `s-1` refers to the first as `order` and to both, in the
/// order written, as `earlier`, whose `s-2` refers to none, and whose `s-3` holds null where
/// a reference would be.
#[test]
fn a_record_reference_is_read_with_its_target_and_named_key_and_joins_that_record() {
    let graph = fixture("facts-graph-references");
    let one = executor(&[("g", &graph)]);
    let shipments = "UNWIND facts('shop', 'shipment', 1) AS g UNWIND g.records AS s";
    let target = "target: {namespace: 'shop', name: 'order', version: 1}";
    assert_eq!(
        rows(&one, &format!("{shipments} RETURN s ORDER BY s.id")),
        [
            format!(
                "s={{id: 's-1', order: {{{target}, key: {{region: 'eu', site: node(g#1)}}}}, \
                 earlier: [{{{target}, key: {{region: 'us', site: node(g#2)}}}}, \
                 {{{target}, key: {{region: 'eu', site: node(g#1)}}}}]}}"
            ),
            // A missing optional reference is no key of the record; an empty list is one.
            "s={id: 's-2', earlier: []}".to_string(),
            // A reference role that holds null is a key of the record, and reads null.
            "s={id: 's-3', order: null}".to_string(),
        ]
    );
    // The key a reference holds is the key of one record of the family it names.
    let orders = "UNWIND facts('shop', 'order', 1) AS og UNWIND og.records AS o";
    let join = format!(
        "{shipments} {orders} WITH g, og, s, o \
         WHERE og.graphId = g.graphId AND factKey(o) = factKey(s.order.key) \
         MATCH (n:IntConstant) WHERE n = o.site \
         RETURN g.graphId AS graph, s.id AS shipment, o.region AS region, n.graphId AS owner, n.value AS value \
         ORDER BY graph"
    );
    assert_eq!(
        rows(&one, &join),
        // A node of a single graph names no graph, as in every single-graph query.
        ["graph='g' shipment='s-1' region='eu' owner=null value=7"]
    );
    // One graph registered twice: a reference resolves in the graph that holds it, so two
    // shipments and four orders make two joins, and the node of the key is that graph's node.
    let two = executor(&[("a", &graph), ("b", &graph)]);
    let keys = format!("{shipments} WITH g,s WHERE s.id = 's-1' RETURN g.graphId AS graph, factKey(s.order.key) AS k ORDER BY graph");
    assert_eq!(rows(&two, &keys), [
        "graph='a' k=['fk1', 'shop', 'order', '1', 'region', 'str', 'eu', 'site', 'node', 'a', '1']",
        "graph='b' k=['fk1', 'shop', 'order', '1', 'region', 'str', 'eu', 'site', 'node', 'b', '1']",
    ]);
    assert_eq!(
        rows(&two, &join),
        [
            "graph='a' shipment='s-1' region='eu' owner='a' value=7",
            "graph='b' shipment='s-1' region='eu' owner='b' value=7",
        ]
    );
    assert_eq!(
        rows(&two, &format!("UNWIND facts('shop', 'order', 1) {STATES}")),
        [
            "graph='a' coverage='COMPLETE' n=2",
            "graph='b' coverage='COMPLETE' n=2",
        ]
    );
}

#[test]
fn a_query_that_does_not_name_the_function_sees_no_record() {
    let graph = fixture("facts-graph");
    let one = executor(&[("g", &graph)]);
    // The graph holds its two nodes: no record became a node, a label, a property or an edge.
    assert_eq!(rows(&one, "MATCH (n) RETURN count(n) AS n"), ["n=2"]);
    assert_eq!(
        rows(
            &one,
            "MATCH (n) RETURN labels(n) AS labels, keys(n) AS keys, n.value AS value ORDER BY value"
        ),
        [
            "labels=['IntConstant', 'Constant'] keys=['id', 'value'] value=7",
            "labels=['IntConstant', 'Constant'] keys=['id', 'value'] value=8"
        ]
    );
    assert_eq!(
        rows(&one, "MATCH (n)-[r]->(m) RETURN count(r) AS edges"),
        ["edges=0"]
    );
}

#[test]
fn definitions_are_compared_over_the_dependency_closure_of_what_is_read_together() {
    let key = fixture("facts-graph");
    let other = fixture("facts-graph-other");
    let both = executor(&[("key", &key), ("other", &other)]);
    // The requested definition is the same in both; the one it depends on is not.
    assert!(
        refused(&both, "RETURN facts('acme.http', 'request', 1) AS f")
            .contains("Conflicting fact definitions for probe:dependency@1")
    );
    assert!(
        refused(&both, "RETURN facts('probe', 'dependency', 1) AS f")
            .contains("Conflicting fact definitions for probe:dependency@1")
    );
    // A definition that depends on neither is read across both, and each graph is read alone.
    assert_eq!(
        rows(
            &both,
            &format!("UNWIND facts('probe', 'complete-empty', 1) {STATES}")
        ),
        [
            "graph='key' coverage='COMPLETE' n=0",
            "graph='other' coverage='COMPLETE' n=0"
        ]
    );
    let alone = executor(&[("other", &other)]);
    assert_eq!(
        rows(
            &alone,
            &format!("UNWIND facts('acme.http', 'request', 1) {STATES}")
        ),
        ["graph='other' coverage='COMPLETE' n=2"]
    );
}

/// `importer-graph` is the Rust importer's own output, a format-3 graph without an inventory:
/// its metadata records that `src/测试.js` was read from `example`, and two call sites whose
/// caller is that class.
#[test]
fn a_call_site_joins_the_origin_its_graph_recorded_for_its_class() {
    let legacy = fixture("importer-graph");
    let one = executor(&[("g", &legacy)]);
    let state = |identity: &str| rows(&one, &format!("UNWIND facts({identity}) {STATES}"));
    // A graph saved before the contract existed answers the definitions its metadata provides,
    // of unknown coverage, and holds no other.
    assert_eq!(
        state("'graphite', 'class-origin', 1"),
        ["graph='g' coverage='UNKNOWN' n=1"]
    );
    assert_eq!(
        state("'graphite', 'artifact-dependency', 1"),
        ["graph='g' coverage='UNKNOWN' n=0"]
    );
    assert_eq!(
        state("'acme.http', 'request', 1"),
        ["graph='g' coverage='ABSENT' n=0"]
    );
    // The origin is the producer's string as stored.
    assert_eq!(
        rows(
            &one,
            "UNWIND facts('graphite', 'class-origin', 1) AS g UNWIND g.records AS r RETURN r"
        ),
        ["r={class: 'src/测试.js', origin: 'example'}"]
    );
    let join = "UNWIND facts('graphite', 'class-origin', 1) AS g UNWIND g.records AS r \
                MATCH (c:CallSite) WHERE c.caller_class = r.class \
                RETURN c.callee_class AS callee, c.callee_name AS name, r.origin AS origin \
                ORDER BY name";
    assert_eq!(
        rows(&one, join),
        [
            "callee='<dynamic>' name='callback' origin='example'",
            "callee='src/测试.js' name='helper' origin='example'",
        ]
    );
    // A class the graph recorded no origin for has none: the callee `<dynamic>` joins nothing.
    assert_eq!(
        rows(
            &one,
            "UNWIND facts('graphite', 'class-origin', 1) AS g UNWIND g.records AS r \
             MATCH (c:CallSite) WHERE c.callee_class = r.class RETURN c.callee_name AS name"
        ),
        ["name='helper'"]
    );
    // Across graphs the origin belongs to the graph that recorded it: joined by graph and class,
    // two call sites in each of two graphs make four rows, and a graph that records no origin
    // (the fact fixture) contributes its state and no row.
    let facts = fixture("facts-graph");
    let three = executor(&[("a", &legacy), ("b", &legacy), ("c", &facts)]);
    assert_eq!(
        rows(
            &three,
            &format!("UNWIND facts('graphite', 'class-origin', 1) {STATES}")
        ),
        [
            "graph='a' coverage='UNKNOWN' n=1",
            "graph='b' coverage='UNKNOWN' n=1",
            "graph='c' coverage='UNKNOWN' n=0",
        ]
    );
    assert_eq!(
        rows(
            &three,
            "UNWIND facts('graphite', 'class-origin', 1) AS g UNWIND g.records AS r \
             MATCH (c:CallSite) WHERE c.graphId = g.graphId AND c.caller_class = r.class \
             RETURN c.graphId AS graph, c.callee_name AS name, r.origin AS origin \
             ORDER BY graph, name"
        ),
        [
            "graph='a' name='callback' origin='example'",
            "graph='a' name='helper' origin='example'",
            "graph='b' name='callback' origin='example'",
            "graph='b' name='helper' origin='example'",
        ]
    );
}

/// `importer-graph` holds completeness evidence its producer (the JavaScript importer) wrote
/// with the empty scope and no method exception; `facts-graph` holds no evidence at all.
#[test]
fn the_completeness_evidence_is_read_as_recorded_and_its_absence_is_not_an_answer() {
    let with = executor(&[("g", &fixture("importer-graph"))]);
    let without = executor(&[("g", &fixture("facts-graph"))]);
    let scope = "UNWIND facts('graphite', 'analysis-scope', 1) AS g \
                 RETURN g.coverage AS coverage, g.records AS records";
    // One record, of what was recorded: a producer without such options records none, and the
    // digest and the budget it had no value for are no keys.
    assert_eq!(
        rows(&with, scope),
        [
            "coverage='UNKNOWN' records=[{include_packages: [], exclude_packages: [], \
          include_libraries: false, library_filters: [], dependency_artifacts: [], \
          dependency_packages: [], dependency_roots: []}]"
        ]
    );
    assert_eq!(rows(&without, scope), ["coverage='UNKNOWN' records=[]"]);
    // No exception recorded and no evidence both list nothing and both stay unknown; the scope
    // above is what tells them apart.
    let gaps = format!("UNWIND facts('graphite', 'method-analysis-gap', 1) {STATES}");
    assert_eq!(rows(&with, &gaps), ["graph='g' coverage='UNKNOWN' n=0"]);
    assert_eq!(rows(&without, &gaps), ["graph='g' coverage='UNKNOWN' n=0"]);
    // The artifacts the evidence lists. This producer (the JavaScript importer) writes evidence
    // and lists none: the definition is held with no record, under unknown coverage, which is
    // not "its input had no artifact". The other graph has no evidence at all and does not hold
    // the definition. The two are different answers.
    let artifacts = "UNWIND facts('graphite', 'analysis-artifact', 1) AS g \
                     RETURN g.graphId AS graph, g.coverage AS coverage, g.records AS records";
    assert_eq!(
        rows(&with, artifacts),
        ["graph='g' coverage='UNKNOWN' records=[]"]
    );
    assert_eq!(
        rows(&without, artifacts),
        ["graph='g' coverage='ABSENT' records=[]"]
    );
    // The functions that already answer from the evidence answer as they did.
    assert_eq!(
        rows(
            &with,
            "MATCH (c:CallSite) RETURN c.callee_name AS name, analysisStatus(c) AS status, \
             dispatchGap(c) AS gap ORDER BY name"
        ),
        [
            "name='callback' status='EXTERNAL' gap='DISPATCH_UNRESOLVED'",
            "name='helper' status='ANALYZED' gap=null",
        ]
    );
}

/// The synthetic identities a graph's metadata records are read as recorded: `facts-graph`
/// holds two, written by the JVM writer; `importer-graph`, whose producer fingerprints
/// nothing, holds the definition and no record, which is not "no synthetic member".
#[test]
fn the_synthetic_identities_a_graph_recorded_are_read_as_recorded() {
    let with = executor(&[("g", &fixture("facts-graph"))]);
    let without = executor(&[("g", &fixture("importer-graph"))]);
    assert_eq!(
        rows(
            &with,
            "UNWIND facts('graphite', 'synthetic-identity', 1) AS g UNWIND g.records AS r \
             RETURN g.coverage AS coverage, r.member AS member, r.identity AS identity"
        ),
        [
            "coverage='UNKNOWN' member='shop.Cart$1' identity='abababababababababababababababab'",
            "coverage='UNKNOWN' member='shop.Cart.lambda$run$0(int)' \
             identity='000102030405060708090a0b0c0d0e0f'",
        ]
    );
    assert_eq!(
        rows(
            &without,
            &format!("UNWIND facts('graphite', 'synthetic-identity', 1) {STATES}")
        ),
        ["graph='g' coverage='UNKNOWN' n=0"]
    );
}

/// The smallest work budget under which `query` answers.
fn smallest_budget(graph: &Arc<Graph>, query: &str) -> u64 {
    (1..10_000)
        .find(|&limit| {
            executor(&[("g", graph)])
                .with_cancel(CancelToken::child_with_limits(
                    CancelToken::new(),
                    60_000,
                    limit,
                ))
                .execute(query, None)
                .is_ok()
        })
        .expect("the query answers under some budget")
}

/// A family derived from the metadata is built whole, so what it will build is charged before
/// it is built. `importer-graph` records one class origin; `facts-graph` two enum cases.
#[test]
fn a_derived_family_is_charged_for_its_source_before_it_is_built() {
    let legacy = fixture("importer-graph");
    let facts = fixture("facts-graph");
    let identity = |namespace: &str, name: &str| graphite_storage::facts::wire::FactIdentity {
        namespace: namespace.into(),
        name: name.into(),
        version: 1,
    };
    // What the graph says it will build is what it builds, for every definition it derives;
    // a stored or unknown definition is none of them.
    for (graph, name, records) in [
        (&legacy, "class-origin", 1),
        (&legacy, "artifact-dependency", 0),
        (&legacy, "enum-declaration", 0),
        (&facts, "enum-declaration", 2),
        (&facts, "class-origin", 0),
        (&facts, "synthetic-identity", 2),
        (&legacy, "synthetic-identity", 0),
        // `importer-graph` holds evidence that lists no duplicate class; `facts-graph` none.
        (&legacy, "duplicate-class", 0),
        (&facts, "duplicate-class", 0),
        // Evidence that lists no artifact.
        (&legacy, "analysis-artifact", 0),
    ] {
        let id = identity("graphite", name);
        assert_eq!(graph.derived_fact_records(&id), Some(records), "{name}");
        let family = graph.fact_family(&id).unwrap().unwrap();
        assert_eq!(family.records.len(), records, "{name}");
    }
    // A graph without evidence does not hold the artifact definition: nothing is charged for
    // it and no family is built.
    let artifacts = identity("graphite", "analysis-artifact");
    assert_eq!(facts.derived_fact_records(&artifacts), Some(0));
    assert!(facts.fact_family(&artifacts).unwrap().is_none());
    assert_eq!(
        facts.derived_fact_records(&identity("acme.http", "request")),
        None
    );
    assert_eq!(
        facts.derived_fact_records(&identity("probe", "absent")),
        None
    );
    // The same call on a definition the graph does not hold costs the graph's own step and
    // nothing else. The one class origin costs four more: one charged before the family is
    // built, one for the record, one for each of its two values. Without the first, three.
    let absent = smallest_budget(&legacy, "RETURN facts('probe', 'absent', 1) AS f");
    let origin = smallest_budget(&legacy, "RETURN facts('graphite', 'class-origin', 1) AS f");
    assert_eq!(origin - absent, 4);
    // A budget below the source's size ends the call before the family exists.
    let query = "RETURN facts('graphite', 'enum-declaration', 1) AS f";
    let missing = "RETURN facts('probe', 'absent', 1) AS f";
    // Match only the projection budget here, after the stored inventory has been checked.
    executor(&[("g", &facts)]).execute(missing, None).unwrap();
    let below = smallest_budget(&facts, missing) + 1;
    assert!(matches!(
        executor(&[("g", &facts)])
            .with_cancel(CancelToken::child_with_limits(
                CancelToken::new(),
                60_000,
                below
            ))
            .execute(query, None),
        Err(CypherError::BudgetExceeded(_))
    ));
}

#[test]
fn the_version_is_an_unsigned_32_bit_integer_and_the_work_is_charged() {
    let graph = fixture("facts-graph");
    let one = executor(&[("g", &graph)]);
    for call in [
        "facts('a', 'b')",
        "facts('a', 1, 1)",
        "facts(1, 'b', 1)",
        "facts('a', 'b', 'c')",
        "facts('a', 'b', 1.5)",
        "facts('a', 'b', 1.0)",
        "facts('a', 'b', 1, 2)",
    ] {
        let message = refused(&one, &format!("RETURN {call} AS f"));
        assert!(
            message.contains("facts() expects namespace, name and a positive integer version"),
            "{call}: {message}"
        );
    }
    for version in ["0", "-1", "4294967296"] {
        let message = refused(&one, &format!("RETURN facts('a', 'b', {version}) AS f"));
        assert!(
            message.contains("facts() expects a positive 32-bit version"),
            "{version}: {message}"
        );
    }
    assert_eq!(
        rows(
            &one,
            &format!("UNWIND facts('a', 'b', 4294967295) {STATES}")
        ),
        ["graph='g' coverage='ABSENT' n=0"]
    );
    // A bounded token is charged for the graph, each record and each value: a budget smaller
    // than the family ends the call, and one that covers it answers.
    let bounded = |limit| {
        executor(&[("g", &graph)]).with_cancel(CancelToken::child_with_limits(
            CancelToken::new(),
            60_000,
            limit,
        ))
    };
    let query = "RETURN facts('acme.http', 'request', 1) AS f";
    assert!(matches!(
        bounded(4).execute(query, None),
        Err(CypherError::BudgetExceeded(4))
    ));
    assert!(bounded(10_000).execute(query, None).is_ok());
}

#[test]
fn references_join_only_the_exact_wire_key_after_reopening_the_jvm_graph() {
    let graph = fixture("facts-graph-references");
    let ex = executor(&[("g", &graph)]);
    let prefix = "UNWIND facts('probe','source',1) AS sg UNWIND sg.records AS s \
                  UNWIND facts('probe','target',1) AS tg UNWIND tg.records AS t \
                  WITH sg,tg,s,t WHERE sg.graphId = tg.graphId AND";
    // Widths, signs of zero, NaN payloads and nested map order (FactGraphFixtureTest).
    let mut expected: Vec<_> = (0..14).map(|i| format!("src='k{i}' dst='k{i}'")).collect();
    expected.sort();
    let direct = format!(
        "{prefix} factKey(t) = factKey(s.link.key) RETURN s.tag AS src,t.tag AS dst ORDER BY src"
    );
    assert_eq!(rows(&ex, &direct), expected);
    let inputs = prefix.split_once("WITH").unwrap().0;
    let keys = "sg.graphId AS g,tg.graphId AS h,factKey(t) AS tk,factKey(s.link.key) AS rk";
    let aliases = format!("{inputs}WITH {keys},s.tag AS src,t.tag AS dst WHERE g=h AND tk=rk RETURN src,dst ORDER BY src");
    assert_eq!(rows(&ex, &aliases), expected);
    for order in ["ASC", "DESC"] {
        let ordered = format!("{inputs}WITH sg,tg,s,t ORDER BY t.tag {order}");
        for projection in [format!("DISTINCT {keys}"), format!("{keys},count(*) AS n")] {
            let pairs = format!("{ordered} WITH {projection}");
            assert_eq!(
                rows(&ex, &format!("{pairs} RETURN count(*) AS total")),
                ["total=196"]
            );
            let joined =
                format!("{pairs} WITH g,h,rk,tk WHERE g=h AND tk=rk RETURN count(*) AS total");
            assert_eq!(rows(&ex, &joined), ["total=14"]);
        }
    }
    let source = "UNWIND facts('probe','source',1) AS g UNWIND g.records AS s";
    let first = format!("{source} WITH s WHERE s.tag='k0' RETURN factKey(s.link.key) AS k,factKey(s) AS u,factKey(null) AS n");
    assert_eq!(
        rows(&ex, &first),
        ["k=['fk1', 'probe', 'target', '1', 'key', 'i32', '1'] u=null n=null"]
    );
    for arg in ["{}", "1", "", "null,null"] {
        assert!(refused(&ex, &format!("RETURN factKey({arg}) AS k"))
            .to_lowercase()
            .contains("factkey"));
    }
    let scalar = format!("{prefix} s.tag='k0' AND t.key = s.link.key.key RETURN count(*) AS n");
    assert_eq!(rows(&ex, &scalar), ["n=4"]);
    let ordinary = format!("{prefix} s.tag = 'k0' AND t.key = 1 RETURN count(*) AS n");
    assert_eq!(rows(&ex, &ordinary), ["n=4"]);
    let public = format!(
        "{prefix} s.tag = 'k0' AND t.tag = 'k1' \
         RETURN keys(t) AS names, s.link.key AS refKey, t.key + 1 AS incremented"
    );
    assert_eq!(
        rows(&ex, &public),
        ["names=['key', 'tag'] refKey={key: 1} incremented=2"]
    );
}
