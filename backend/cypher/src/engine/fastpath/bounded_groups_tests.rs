//! Correctness and source-access contracts, never timing/performance evidence.
use super::*;
use crate::engine::{CancelToken, Source};
use crate::parser::parse;
use crate::CypherError;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

fn fixture() -> Option<Arc<Graph>> {
    let Some(path) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        assert!(std::env::var_os("GRAPHITE_REQUIRE_ALL_TYPES_FIXTURES").is_none());
        return None;
    };
    Some(Arc::new(Graph::load(Path::new(&path)).unwrap()))
}

fn sources(graph: &Arc<Graph>, ids: &[&str]) -> Vec<Source> {
    ids.iter()
        .map(|id| Source {
            id: Arc::from(*id),
            graph: graph.clone(),
        })
        .collect()
}

fn columns() -> Vec<String> {
    vec!["value".into(), "c".into()]
}

fn old<T>(run: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            DISABLED.with(|flag| flag.set(self.0));
        }
    }
    let _reset = Reset(DISABLED.with(|flag| flag.replace(true)));
    run()
}

fn same(actual: &QueryResult, expected: &QueryResult) {
    assert_eq!(actual.columns, expected.columns);
    assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
    assert_eq!(actual.more, expected.more);
}

fn raw(ex: &Executor, field: usize, bound: usize, descending: bool) -> QueryResult {
    let order = if descending { " ORDER BY c DESC" } else { "" };
    let query = format!(
        "MATCH(n:CallSite) RETURN n.{} AS value, count(*) AS c{order} LIMIT {bound}",
        CALL_SITE_FIELDS[field]
    );
    grouped_call_site_property_with_counts(
        ex,
        &parse(&query).unwrap(),
        raw_call_site_property_counts,
    )
    .unwrap()
    .unwrap()
}

#[test]
fn cached_hashes_keep_distinct_strings_after_table_growth() {
    let texts: Vec<_> = (0..128).map(|i| format!("group-{i}")).collect();
    let mut groups = HashTable::new();
    for (i, text) in texts.iter().enumerate() {
        insert_hashed_group(
            &mut groups,
            7,
            text,
            Group {
                count: 1,
                first: (i, 1),
            },
        )
        .unwrap();
    }
    insert_hashed_group(
        &mut groups,
        7,
        &texts[5],
        Group {
            count: 3,
            first: (0, 8),
        },
    )
    .unwrap();

    assert_eq!(groups.len(), texts.len());
    for (i, text) in texts.iter().enumerate() {
        let group = groups.find(7, |entry| entry.text == text).unwrap();
        assert_eq!(group.count, if i == 5 { 4 } else { 1 });
        assert_eq!(group.first, if i == 5 { (0, 8) } else { (i as u32, 1) });
    }
}

#[test]
fn bounded_rows_match_raw_global_counts_order_ties_and_complete_provenance() {
    let Some(graph) = fixture() else { return };
    for cross in [false, true] {
        for ids in [["z-first", "a-later"], ["same", "same"]] {
            let ex = Executor::new(sources(&graph, &ids), cross);
            for field in 0..CALL_SITE_FIELDS.len() {
                for descending in [false, true] {
                    for bound in [0, 1, 7, 65_536] {
                        let actual = bounded_call_site_groups(
                            &ex,
                            field,
                            &columns(),
                            bound,
                            None,
                            descending,
                        )
                        .unwrap()
                        .expect("bounded certified path");
                        same(&actual, &raw(&ex, field, bound, descending));
                    }
                }
            }
        }
    }
}

#[test]
fn with_filter_uses_complete_global_counts_before_selection_and_provenance() {
    let Some(graph) = fixture() else { return };
    let ids = ["z", "x", "v", "t", "b", "a"];
    let ex = Executor::new(sources(&graph, &ids), true);
    for (field, property) in CALL_SITE_FIELDS.iter().enumerate() {
        let total = raw(&ex, field, 65_536, false);
        for minimum in [0, 5, i64::MAX] {
            for bound in [0, 1, 50] {
                let actual =
                    bounded_call_site_groups(&ex, field, &columns(), bound, Some(minimum), false)
                        .unwrap()
                        .expect("bounded filtered path");
                let mut expected = total.clone();
                expected
                    .rows
                    .retain(|r| matches!(r["c"], Value::Int(n) if n>minimum));
                expected.rows.truncate(bound);
                same(&actual, &expected);
                let query = format!("MATCH(n:CallSite) WITH n.{property} AS value,count(*) AS c WHERE c > {minimum} RETURN value,c LIMIT {bound}");
                let pipeline = ex.execute(&query, None).unwrap();
                let previous = old(|| ex.execute(&query, None)).unwrap();
                same(&pipeline, &previous);
                same(&pipeline, &expected);
            }
        }
    }
}

#[test]
fn unsupported_bounds_aliases_and_predicates_decline_without_rows() {
    let ex = Executor::new(Vec::new(), true);
    for names in [
        vec!["one".into()],
        vec!["same".into(), "same".into()],
        vec!["".into(), "count".into()],
        vec!["value".into(), "\0hidden".into()],
    ] {
        assert!(bounded_call_site_groups(&ex, 0, &names, 1, None, false)
            .unwrap()
            .is_none());
    }
    for (field, limit, minimum) in [(4, 1, None), (0, 65_537, None), (0, 1, Some(-1))] {
        assert!(
            bounded_call_site_groups(&ex, field, &columns(), limit, minimum, false)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn additional_labels_match_the_real_generic_pipeline_not_an_index_only_counter() {
    let Some(graph) = fixture() else { return };
    let ex = Executor::new(sources(&graph, &["z", "a"]), true);
    for labels in ["CallSite:Field", "CallSite:Unknown"] {
        let query=format!("MATCH(n:{labels}) RETURN n.callee_class AS value,count(*) AS c ORDER BY c DESC LIMIT 20");
        assert!(grouped_call_site_property(&ex, &parse(&query).unwrap())
            .unwrap()
            .is_none());
        let actual = ex.execute(&query, None).unwrap();
        let expected = ex
            .execute(&format!("UNWIND [0] AS seed {query}"), None)
            .unwrap();
        same(&actual, &expected);
        assert!(actual.rows.is_empty());
    }
    let query="MATCH(n:cAlLsItE:CallSiteNode) RETURN n.callee_class AS value,count(*) AS c ORDER BY c DESC LIMIT 7";
    let actual = grouped_call_site_property(&ex, &parse(query).unwrap())
        .unwrap()
        .expect("valid aliases");
    let expected = ex
        .execute(&format!("UNWIND [0] AS seed {query}"), None)
        .unwrap();
    same(&actual, &expected);
    for labels in [
        "CallSite:Field",
        "CallSite:Unknown",
        "CallSite:CallSiteNode",
    ] {
        let count_query = format!("MATCH(n:{labels}) RETURN count(*) AS c");
        let clauses = parse(&count_query).unwrap();
        let admitted = count_star(&ex, &clauses).unwrap();
        assert_eq!(admitted.is_some(), labels == "CallSite:CallSiteNode");
        assert_eq!(
            crate::engine::partition::PartitionPlan::build(&ex, &clauses).is_some(),
            labels == "CallSite:CallSiteNode"
        );
        same(
            &ex.execute(&count_query, None).unwrap(),
            &ex.execute(&format!("UNWIND [0] AS seed {count_query}"), None)
                .unwrap(),
        );
        let with_query = format!("MATCH(n:{labels}) WITH n.callee_class AS value,count(*) AS c WHERE c > 5 RETURN value,c LIMIT 50");
        same(
            &ex.execute(&with_query, None).unwrap(),
            &ex.execute(&format!("UNWIND [0] AS seed {with_query}"), None)
                .unwrap(),
        );
    }
}

struct Variant(PathBuf);
impl Drop for Variant {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn variant(
    graph: &Graph,
    ids: &[u32],
    broken_index: bool,
    bad_field: Option<usize>,
) -> (Variant, Arc<Graph>) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = Variant(std::env::temp_dir().join(format!(
        "graphite-bounded-groups-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    std::fs::create_dir(&path.0).unwrap();
    for entry in std::fs::read_dir(&graph.dir).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        let name = entry.file_name();
        // A copy that rewrites files is a graph written before manifests: its seal would refuse it.
        if name == "graph.manifest" {
            continue;
        }
        if name == "graph.typeindex"
            || (broken_index && name == "graph.callsite-string-index")
            || (bad_field.is_some() && name == "graph.nodedata")
        {
            continue;
        }
        std::fs::hard_link(entry.path(), path.0.join(name)).unwrap();
    }
    let original = std::fs::read(graph.dir.join("graph.typeindex")).unwrap();
    let mut bytes = original[..4].to_vec();
    bytes.extend(1i32.to_be_bytes());
    bytes.push(TAG_CALL_SITE_NODE);
    bytes.extend((ids.len() as i32).to_be_bytes());
    bytes.extend(21i64.to_be_bytes());
    for id in ids {
        bytes.extend(id.to_be_bytes());
    }
    std::fs::write(path.0.join("graph.typeindex"), bytes).unwrap();
    if broken_index {
        let mut bytes = std::fs::read(graph.dir.join("graph.callsite-string-index")).unwrap();
        bytes[76..80].copy_from_slice(&u32::MAX.to_be_bytes());
        std::fs::write(path.0.join("graph.callsite-string-index"), bytes).unwrap();
    }
    if let Some(field) = bad_field {
        let id = *ids.last().unwrap();
        let start = graph.node_offset(id).unwrap() + graphite_storage::node::NODE_HEADER_BYTES;
        let mut bytes = graph.nodedata().to_vec();
        let at = start + field * 4;
        bytes[at..at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        std::fs::write(path.0.join("graph.nodedata"), bytes).unwrap();
    }
    graphite_storage::manifest::GraphManifest::write_dir(&path.0).unwrap();
    let loaded = Arc::new(Graph::load(&path.0).unwrap());
    (path, loaded)
}

fn valid_subset(graph: &Graph, ids: &mut [u32]) -> (Variant, Arc<Graph>) {
    ids.sort_unstable();
    let (path, stale) = variant(graph, ids, false, None);
    drop(stale);
    // An absent accelerator is rebuilt from exactly this fixture's selected
    // real node domain; the original directory is never changed.
    crate::engine::legacy_fixture::call_sites(graph, &path.0, ids);
    let loaded = Arc::new(Graph::load(&path.0).unwrap());
    assert!(loaded
        .validated_ordered_call_site(2, || Ok::<_, ()>(()))
        .unwrap()
        .is_some());
    (path, loaded)
}

#[test]
fn later_sources_change_winners_threshold_and_complete_tie_provenance() {
    let Some(graph) = fixture() else { return };
    let index = graph
        .validated_ordered_call_site(2, || Ok::<_, ()>(()))
        .unwrap()
        .unwrap();
    let mut groups = index
        .property_values(2, false)
        .unwrap()
        .filter(|(_, nodes)| nodes.len() >= 8)
        .map(|(sid, nodes)| {
            (
                nodes.first().unwrap(),
                sid,
                nodes.take(8).collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    groups.sort_unstable_by_key(|(first, _, _)| *first);
    let a = &groups[0];
    let b = &groups[1];
    let mut left_ids = a.2[..3]
        .iter()
        .chain(b.2[..1].iter())
        .copied()
        .collect::<Vec<_>>();
    let (_left, left) = valid_subset(&graph, &mut left_ids);
    let mut right_ids = a.2[..1]
        .iter()
        .chain(b.2[..8].iter())
        .copied()
        .collect::<Vec<_>>();
    let (_right, right) = valid_subset(&graph, &mut right_ids);
    let ex = Executor::new(
        vec![
            Source {
                id: Arc::from("z-first"),
                graph: left.clone(),
            },
            Source {
                id: Arc::from("a-later"),
                graph: right,
            },
        ],
        true,
    );
    for minimum in [None, Some(5)] {
        let actual = bounded_call_site_groups(&ex, 2, &columns(), 1, minimum, minimum.is_none())
            .unwrap()
            .expect("bounded winner path");
        assert_eq!(actual.rows.len(), 1);
        assert_eq!(actual.rows[0]["value"].as_str(), Some(graph.str(b.1)));
        assert!(matches!(actual.rows[0]["c"], Value::Int(9)));
        assert_eq!(
            QueryResult::graph_ids(&actual.rows[0]),
            ["a-later", "z-first"]
        );
        if minimum.is_none() {
            same(&actual, &raw(&ex, 2, 1, true));
        }
    }
    let equal_threshold = bounded_call_site_groups(&ex, 2, &columns(), 1, Some(9), false)
        .unwrap()
        .expect("strict threshold path");
    assert!(equal_threshold.rows.is_empty());
    let mut tie_ids = a.2[..1]
        .iter()
        .chain(b.2[..3].iter())
        .copied()
        .collect::<Vec<_>>();
    let (_tie, tie) = valid_subset(&graph, &mut tie_ids);
    let ex = Executor::new(
        vec![
            Source {
                id: Arc::from("z-first"),
                graph: left,
            },
            Source {
                id: Arc::from("a-later"),
                graph: tie,
            },
        ],
        true,
    );
    let actual = bounded_call_site_groups(&ex, 2, &columns(), 2, None, true)
        .unwrap()
        .expect("stable count ties");
    same(&actual, &raw(&ex, 2, 2, true));
    assert_eq!(
        actual
            .rows
            .iter()
            .map(|row| row["value"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [graph.str(a.1), graph.str(b.1)]
    );
    assert!(actual
        .rows
        .iter()
        .all(|row| matches!(row["c"], Value::Int(4))));
    assert!(actual
        .rows
        .iter()
        .all(|row| QueryResult::graph_ids(row) == ["a-later", "z-first"]));
}

fn outcome(run: impl FnOnce() -> CypherResult<Option<QueryResult>>) -> String {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(result) => format!("{result:?}"),
        Err(payload) => format!(
            "panic:{}",
            payload
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| payload.downcast_ref::<&str>().unwrap().to_string())
        ),
    }
}

#[test]
fn empty_domains_have_no_fictional_groups_and_unproved_sources_fall_back_even_at_zero() {
    let Some(graph) = fixture() else { return };
    let ids = graph.ids_by_tag(TAG_CALL_SITE_NODE);
    let (empty_dir, stale) = variant(&graph, &[], true, None);
    drop(stale);
    crate::engine::legacy_fixture::call_sites(&graph, &empty_dir.0, &[]);
    let empty = Arc::new(Graph::load(&empty_dir.0).unwrap());
    for input in [Vec::new(), sources(&empty, &["z", "a"])] {
        let result =
            bounded_call_site_groups(&Executor::new(input, true), 0, &columns(), 1, None, true)
                .unwrap()
                .expect("empty domain");
        assert!(result.rows.is_empty());
    }
    let mut duplicate = ids.to_vec();
    duplicate.insert(0, ids[0]);
    let mut reversed = ids.to_vec();
    reversed.reverse();
    let mut phantom = ids.to_vec();
    phantom.push(u32::MAX);
    for (chosen, broken, bad_field) in [
        (duplicate, false, None),
        (reversed, false, None),
        (phantom, false, None),
        (ids[..ids.len() - 1].to_vec(), false, None),
        (ids.to_vec(), true, None),
        (ids.to_vec(), false, Some(0)),
        (ids.to_vec(), false, Some(1)),
    ] {
        let (_path, changed) = variant(&graph, &chosen, broken, bad_field);
        for earlier in [false, true] {
            let mut input = sources(&graph, &["first", "last"]);
            input[usize::from(!earlier)].graph = changed.clone();
            let ex = Executor::new(input, true);
            for limit in [0, 1] {
                let result = bounded_call_site_groups(&ex, 0, &columns(), limit, None, true);
                if chosen.len() != ids.len() || chosen.contains(&u32::MAX) {
                    assert!(matches!(result, Err(CypherError::Integrity { .. })));
                } else if bad_field == Some(1) {
                    assert!(result.unwrap().is_some());
                } else {
                    assert!(result.unwrap().is_none());
                }
                let clauses=parse(&format!("MATCH(n:CallSite) RETURN n.caller_class AS value,count(*) AS c ORDER BY c DESC LIMIT {limit}")).unwrap();
                assert_eq!(
                    outcome(|| grouped_call_site_property(&ex, &clauses)),
                    outcome(|| grouped_call_site_property_with_counts(
                        &ex,
                        &clauses,
                        raw_call_site_property_counts
                    ))
                );
            }
        }
    }
}

#[test]
fn cached_certificate_cancellation_and_timeout_precede_zero_limit() {
    let Some(graph) = fixture() else { return };
    for field in 0..CALL_SITE_FIELDS.len() {
        assert!(graph
            .validated_ordered_call_site(field, || Ok::<_, ()>(()))
            .unwrap()
            .is_some());
    }
    for timeout in [false, true] {
        let cancel = CancelToken::new();
        if timeout {
            cancel.timeout(60_000);
        } else {
            cancel.cancel();
        }
        let ex = Executor::new(sources(&graph, &["z", "a"]), true).with_cancel(cancel);
        for limit in [0, 1] {
            let error =
                bounded_call_site_groups(&ex, 0, &columns(), limit, None, true).unwrap_err();
            assert!(matches!(
                error,
                CypherError::Cancelled | CypherError::Timeout(60_000)
            ));
        }
    }
}

// Independent persisted Java string-table writer, ratio=1, UTF-16 code units.
fn utf(out: &mut Vec<u8>, value: &str) {
    out.extend((value.len() as u16).to_be_bytes());
    out.extend(value.as_bytes());
}
fn descriptor(out: &mut Vec<u8>, name: &str, fields: &[(u8, &str)]) {
    out.push(0x72);
    utf(out, name);
    out.extend(0i64.to_be_bytes());
    out.push(2);
    out.extend((fields.len() as u16).to_be_bytes());
    for (kind, name) in fields {
        out.push(*kind);
        utf(out, name);
        if *kind == b'L' || *kind == b'[' {
            out.push(0x74);
            utf(out, "Ljava/lang/Object;");
        }
    }
    out.extend([0x78, 0x70]);
}
fn serialized(units: &[Vec<u16>]) -> Vec<u8> {
    let mut out = vec![0xac, 0xed, 0, 5, 0x73];
    descriptor(
        &mut out,
        "it.unimi.dsi.util.FrontCodedStringList",
        &[(b'Z', "utf8"), (b'L', "charFrontCodedList")],
    );
    out.extend([0, 0x73]);
    descriptor(
        &mut out,
        "it.unimi.dsi.fastutil.chars.CharArrayFrontCodedList",
        &[(b'I', "n"), (b'I', "ratio"), (b'[', "array")],
    );
    out.extend((units.len() as i32).to_be_bytes());
    out.extend(1i32.to_be_bytes());
    out.push(0x75);
    descriptor(&mut out, "[C", &[]);
    out.extend((units.iter().map(|s| s.len() + 1).sum::<usize>() as i32).to_be_bytes());
    for value in units {
        assert!(value.len() < 0x8000);
        out.extend((value.len() as u16).to_be_bytes());
        for unit in value {
            out.extend(unit.to_be_bytes());
        }
    }
    out
}

// Correctness-only mutations of real persisted CallSite records. Rebuild the
// optional CSR from those records, never from the merge implementation.
fn text_variant(graph: &Graph, texts: &[&str], extra: &[&str]) -> (Variant, Arc<Graph>) {
    let ids = &graph.ids_by_tag(TAG_CALL_SITE_NODE)[..texts.len()];
    // Install the actual selected records before editing their dictionary. A
    // shortened type index alone still describes a graph with extra occurrences.
    let (path, subset) = valid_subset(graph, &mut ids.to_vec());
    let graph = subset.as_ref();
    let mut dictionary = (0..graph.strings().len())
        .map(|sid| graph.strings().get(sid))
        .chain(texts.iter().chain(extra).copied())
        .collect::<Vec<_>>();
    dictionary.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    dictionary.dedup();
    for file in [
        "graph.strings",
        "graph.strings.identity",
        "graph.nodedata",
        "graph.callsite-string-index",
        "graph.callsite-string-content.identity",
    ] {
        let file = path.0.join(file);
        if file.exists() {
            std::fs::remove_file(file).unwrap();
        }
    }
    let units = dictionary
        .iter()
        .map(|text| text.encode_utf16().collect())
        .collect::<Vec<_>>();
    std::fs::write(path.0.join("graph.strings"), serialized(&units)).unwrap();
    let mut data = graph.nodedata().to_vec();
    for (&id, text) in ids.iter().zip(texts) {
        let sid = dictionary.iter().position(|entry| entry == text).unwrap() as u32;
        let start = graph.node_offset(id).unwrap() + graphite_storage::node::NODE_HEADER_BYTES;
        let mut method = start;
        for _ in 0..2 {
            let params = i32::from_be_bytes(data[method + 8..method + 12].try_into().unwrap())
                .max(0) as usize;
            // Keep parameter/return texts intact after inserting new dictionary entries.
            for at in (method + 12..=method + 12 + params * 4).step_by(4) {
                let old_sid = u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
                let old_text = graph.str(old_sid);
                let new_sid = dictionary
                    .iter()
                    .position(|entry| *entry == old_text)
                    .unwrap() as u32;
                data[at..at + 4].copy_from_slice(&new_sid.to_be_bytes());
            }
            for at in [method, method + 4] {
                data[at..at + 4].copy_from_slice(&sid.to_be_bytes());
            }
            method += 16 + params * 4;
        }
    }
    std::fs::write(path.0.join("graph.nodedata"), data).unwrap();
    graphite_storage::manifest::GraphManifest::write_dir(&path.0).unwrap();
    let loaded = Arc::new(Graph::load(&path.0).unwrap());
    for (&id, text) in ids.iter().zip(texts) {
        use graphite_storage::node::NodeKind;
        let NodeKind::CallSite {
            caller: old_caller,
            callee: old_callee,
            line: old_line,
            receiver: old_receiver,
            arguments: old_arguments,
            ..
        } = graph.node(id).unwrap().kind
        else {
            panic!("real CallSite")
        };
        let NodeKind::CallSite {
            caller,
            callee,
            line,
            receiver,
            arguments,
            ..
        } = loaded.node(id).unwrap().kind
        else {
            panic!("preserved CallSite")
        };
        assert_eq!(
            (line, receiver, arguments),
            (old_line, old_receiver, old_arguments)
        );
        for (new, old) in [(caller, old_caller), (callee, old_callee)] {
            assert_eq!(loaded.str(new.declaring_class), *text);
            assert_eq!(loaded.str(new.name), *text);
            assert_eq!(loaded.str(new.return_type), graph.str(old.return_type));
            assert_eq!(
                new.parameter_types
                    .iter()
                    .map(|sid| loaded.str(*sid))
                    .collect::<Vec<_>>(),
                old.parameter_types
                    .iter()
                    .map(|sid| graph.str(*sid))
                    .collect::<Vec<_>>()
            );
        }
    }
    assert!(loaded
        .validated_ordered_call_site(2, || Ok::<_, ()>(()))
        .unwrap()
        .is_some());
    (path, loaded)
}

#[test]
fn merge_unicode_dictionaries_with_different_ids_and_interleaved_exhaustion() {
    let Some(graph) = fixture() else { return };
    let (_a, a) = text_variant(&graph, &["\u{e000}", "a", "\u{10000}", "\u{10000}"], &[]);
    let (_b, b) = text_variant(
        &graph,
        &["\u{10000}", "z", "\u{e000}"],
        &["\u{ff}", "fixture-only-before-astral"],
    );
    let (_c, c) = text_variant(&graph, &["a", "\u{e000}", "z", "z"], &["\u{fe}", "\u{fd}"]);
    assert_ne!(
        a.strings().index_of("\u{10000}"),
        b.strings().index_of("\u{10000}")
    );
    let ex = Executor::new(
        vec![
            Source {
                id: Arc::from("z-first"),
                graph: a,
            },
            Source {
                id: Arc::from("a-second"),
                graph: b,
            },
            Source {
                id: Arc::from("middle"),
                graph: c,
            },
        ],
        true,
    );
    let ids = graph.ids_by_tag(TAG_CALL_SITE_NODE);
    let mut merged = Vec::new();
    assert!(merge_groups(&ex, 2, &mut |value, group| {
        merged.push((value, group.count, group.first));
        Ok(())
    })
    .unwrap()
    .is_some());
    // Java orders the supplementary character before U+E000. Counts and
    // first positions still come from the original per-source postings.
    assert_eq!(
        merged,
        [
            ("a", 2, (0, ids[1])),
            ("z", 3, (1, ids[1])),
            ("\u{10000}", 3, (0, ids[2])),
            ("\u{e000}", 3, (0, ids[0])),
        ]
    );
    for descending in [false, true] {
        for limit in [0, 1, 2, 10] {
            for minimum in [None, Some(2), Some(3)] {
                let actual =
                    bounded_call_site_groups(&ex, 2, &columns(), limit, minimum, descending)
                        .unwrap()
                        .unwrap();
                let mut expected = raw(&ex, 2, 100, descending);
                expected.rows.retain(|row| match row["c"] {
                    Value::Int(count) => minimum.is_none_or(|min| count > min),
                    _ => panic!("count must be an integer"),
                });
                expected.rows.truncate(limit);
                same(&actual, &expected);
            }
        }
    }
    let actual = bounded_call_site_groups(&ex, 2, &columns(), 10, None, true)
        .unwrap()
        .unwrap();
    assert_eq!(
        actual
            .rows
            .iter()
            .map(|row| (
                row["value"].as_str().unwrap(),
                match row["c"] {
                    Value::Int(n) => n,
                    _ => panic!("integer"),
                }
            ))
            .collect::<Vec<_>>(),
        [("\u{e000}", 3), ("\u{10000}", 3), ("z", 3), ("a", 2)]
    );
    assert_eq!(
        QueryResult::graph_ids(&actual.rows[0]),
        ["a-second", "middle", "z-first"]
    );
}

#[test]
fn merge_cancellation_and_timeout_after_partial_progress_never_complete() {
    let Some(graph) = fixture() else { return };
    let (_path, changed) = text_variant(&graph, &["a", "b", "c"], &[]);
    for timeout in [false, true] {
        let token = CancelToken::new();
        let ex = Executor::new(sources(&changed, &["first", "second", "third"]), true)
            .with_cancel(token.clone());
        let mut seen = 0;
        let result = merge_groups(&ex, 2, &mut |_, _| {
            seen += 1;
            if seen == 1 {
                if timeout {
                    token.timeout(60_000);
                } else {
                    token.cancel();
                }
            }
            Ok(())
        });
        assert!(seen >= 1);
        assert!(matches!(
            result,
            Err(CypherError::Cancelled | CypherError::Timeout(60_000))
        ));
        let retry = Executor::new(ex.sources.clone(), true);
        same(
            &bounded_call_site_groups(&retry, 2, &columns(), 3, None, true)
                .unwrap()
                .unwrap(),
            &raw(&retry, 2, 3, true),
        );
    }
}

#[test]
fn direct_and_ancestor_work_budgets_keep_hash_aggregation() {
    let Some(graph) = fixture() else { return };
    let (_path, changed) = text_variant(&graph, &["a", "b", "a"], &[]);
    for inherited in [false, true] {
        for limit in [0, 1, 100_000] {
            let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, limit);
            let token = if inherited {
                Arc::new(CancelToken {
                    parent: Some(budget.clone()),
                    ..CancelToken::default()
                })
            } else {
                budget.clone()
            };
            let ex = Executor::new(sources(&changed, &["first", "second", "third"]), true)
                .with_cancel(token);
            let before = MERGES.with(|count| count.get());
            let actual = bounded_call_site_groups(&ex, 2, &columns(), 10, None, true);
            assert_eq!(MERGES.with(|count| count.get()), before);
            if limit == 100_000 {
                let unbudgeted = Executor::new(ex.sources.clone(), true);
                same(&actual.unwrap().unwrap(), &raw(&unbudgeted, 2, 10, true));
            } else {
                assert!(matches!(actual, Err(CypherError::BudgetExceeded(_))));
            }
            assert!(
                budget
                    .work
                    .as_ref()
                    .unwrap()
                    .consumed
                    .load(Ordering::Relaxed)
                    > 0
            );
        }
    }
}
