//! Untimed path probes. Collect only committed dispatches on the executor thread.
use super::*;
use serde_json::Value as Json;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::Path;

thread_local! {
    static PATHS: RefCell<Option<BTreeSet<&'static str>>> = const { RefCell::new(None) };
}

pub(super) fn hit(path: &'static str) {
    PATHS.with_borrow_mut(|paths| {
        if let Some(paths) = paths {
            paths.insert(path);
        }
    });
}

fn trace(ex: &Executor, query: &str) -> (CypherResult<QueryResult>, String) {
    PATHS.set(Some(BTreeSet::new()));
    let result = ex.execute(query, Some(1000));
    let paths = PATHS
        .take()
        .unwrap()
        .into_iter()
        .collect::<Vec<_>>()
        .join(",");
    (result, paths)
}

#[test]
fn query_path_probes_do_not_carry_over_between_requests() {
    let graph = Arc::new(
        Graph::load(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../storage/fixtures/importer-graph")
                .as_path(),
        )
        .unwrap(),
    );
    let sources = ["a", "b"].map(|id| Source {
        id: id.into(),
        graph: graph.clone(),
    });
    let ex = Executor::new(sources.to_vec(), true)
        .with_compact()
        .with_probe();
    let (count, paths) = trace(&ex, "MATCH (n) RETURN count(*) AS total");
    assert_eq!(paths, "count-index");
    assert!(
        matches!(count.unwrap().rows[0]["total"], Value::Int(n) if n == 2 * graph.node_count() as i64)
    );
    let (literal, paths) = trace(&ex, "RETURN 7 AS x");
    assert!(paths.is_empty());
    assert!(matches!(literal.unwrap().rows[0]["x"], Value::Int(7)));
}

fn real_sources(catalog: &Json) -> Vec<Source> {
    let manifest = std::path::PathBuf::from(std::env::var_os("GRAPHITE_PATH_MANIFEST").unwrap());
    let mut sources = Vec::new();
    let mut ids = BTreeSet::new();
    for line in fs::read_to_string(&manifest)
        .unwrap()
        .lines()
        .filter(|s| !s.starts_with('#') && !s.is_empty())
    {
        let fields = line.split('\t').collect::<Vec<_>>();
        assert_eq!(fields.len(), 6);
        assert_eq!(catalog["graphs"][fields[0]], fields[5]);
        assert!(ids.insert(fields[0].to_owned()));
        sources.push(Source {
            id: fields[0].into(),
            graph: Arc::new(Graph::load(&manifest.parent().unwrap().join(fields[1])).unwrap()),
        });
    }
    assert_eq!(sources.len(), 64);
    sources.sort_by(|a, b| a.id.cmp(&b.id));
    sources
}

#[test]
#[ignore = "requires the verified real64 manifest and a fresh output path"]
fn query_path_real64() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benchmark/query-paths");
    let catalog: Json =
        serde_json::from_slice(&fs::read(dir.join("catalog.json")).unwrap()).unwrap();
    let sources = real_sources(&catalog);
    let ex = Executor::new(sources, true).with_compact().with_probe();
    let output = std::env::var_os("GRAPHITE_PATH_TRACE").unwrap();
    let mut file = fs::File::create_new(&output).unwrap();
    writeln!(file, "case\tquery_sha256\trows\tdispatches").unwrap();
    let mut failed = Vec::new();
    for (id, case) in catalog["cases"].as_object().unwrap() {
        let (result, paths) = trace(&ex, case["query"].as_str().unwrap());
        let rows = match result {
            Ok(result) if !paths.is_empty() => result
                .compact
                .map_or(result.rows.len(), |c| c.values.len())
                .to_string(),
            other => {
                eprintln!("{id} missing trace or execution error: {:?}", other.err());
                failed.push(id);
                "unavailable".into()
            }
        };
        writeln!(
            file,
            "{id}\t{}\t{rows}\t{paths}",
            case["sha256"].as_str().unwrap()
        )
        .unwrap();
    }
    assert!(failed.is_empty(), "{failed:?}");
    let expected = fs::read_to_string(dir.join("dispatch.tsv")).unwrap();
    let actual = fs::read_to_string(output).unwrap();
    compare_dispatches(&expected, &actual).unwrap();
}

fn compare_dispatches(expected: &str, actual: &str) -> Result<(), String> {
    if expected.lines().count() != actual.lines().count() {
        return Err("trace length changed".into());
    }
    for (pinned, observed) in expected.lines().zip(actual.lines()) {
        if pinned != observed {
            return Err(format!("expected {pinned}, observed {observed}"));
        }
    }
    Ok(())
}

#[test]
fn query_path_drift_detects_changed_or_missing_nested_dispatch() {
    let known = "co-use\tpartition,pair-unwind,dense-mask\n";
    for actual in [
        known.replace("dense-mask", "sparse-mask"),
        known.replace(",dense-mask", ""),
        String::new(),
    ] {
        assert!(compare_dispatches(known, &actual).is_err());
    }
}

// Direct storage walk, independent of the parser, evaluator and match plans.
// Match relationship-simple trails, including cycles through earlier nodes.
fn trails(g: &Graph, id: u32, used: &mut Vec<graphite_storage::Edge>) -> u64 {
    let mut count = u64::from(used.len() >= 3);
    if used.len() < 5 {
        for e in g.outgoing(id) {
            if e.family() == graphite_storage::EdgeFamily::DataFlow && !used.contains(&e) {
                used.push(e);
                count += trails(g, e.to, used);
                used.pop();
            }
        }
    }
    count
}

#[test]
#[ignore = "requires verified real64 graphs"]
fn query_path_mixed_oracle() {
    check_storage_oracle("oracle.json");
}

#[test]
#[ignore = "requires the legacy pilot graphs"]
fn legacy_mixed_storage_oracle() {
    check_storage_oracle("pilot/oracle.json");
}

fn check_storage_oracle(pin: &str) {
    use graphite_storage::node::{NodeKind, TAG_CALL_SITE_NODE, TAG_STRING_CONSTANT};
    use serde_json::json;
    use std::collections::BTreeMap;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benchmark/query-paths");
    let catalog: Json =
        serde_json::from_slice(&fs::read(dir.join("catalog.json")).unwrap()).unwrap();
    let sources = real_sources(&catalog);
    let mut targets = BTreeMap::new();
    let mut fanout = BTreeMap::new();
    let mut deep = BTreeMap::new();
    for source in &sources {
        let g = &source.graph;
        let mut peak = 0;
        let mut paths = 0;
        for &id in g.ids_by_tag(TAG_STRING_CONSTANT) {
            peak = peak.max(
                g.outgoing(id)
                    .filter(|e| e.family() == graphite_storage::EdgeFamily::DataFlow)
                    .count(),
            );
            let NodeKind::StringConstant(key) = g.node(id).unwrap().kind else {
                panic!("bad string tag")
            };
            if g.str(key).contains("http") {
                paths += trails(g, id, &mut Vec::new());
            }
        }
        if peak > 0 {
            fanout.insert(source.id.as_ref(), peak);
        }
        if paths > 0 {
            deep.insert(source.id.as_ref(), paths);
        }
        for &id in g.ids_by_tag(TAG_CALL_SITE_NODE) {
            let target = g.str(g.call_site_strings(id).unwrap().callee_class);
            let entry = targets.entry(target).or_insert((0u64, BTreeSet::new()));
            entry.0 += 1;
            entry.1.insert(source.id.as_ref());
        }
    }
    let mut ranked = targets.into_iter().collect::<Vec<_>>();
    ranked.sort_by_key(|(name, (calls, _))| (std::cmp::Reverse(*calls), *name));
    ranked.truncate(20);
    assert!(fanout.values().copied().max().unwrap() >= 1000);
    assert!(deep.len() > 1);
    let (_, (first, _)) = ranked[0];
    let (_, (last, _)) = ranked[19];
    assert!(first > last);
    let expected = json!({"fanout":fanout,"deep":deep,"skew":ranked});
    if let Some(path) = std::env::var_os("GRAPHITE_PATH_ORACLE") {
        fs::File::create_new(path)
            .unwrap()
            .write_all(&serde_json::to_vec_pretty(&expected).unwrap())
            .unwrap();
    } else {
        let pinned: Json = serde_json::from_slice(&fs::read(dir.join(pin)).unwrap()).unwrap();
        assert_eq!(expected, pinned);
    }
}
