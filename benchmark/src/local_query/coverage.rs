//! Enumerate the production constructors, including repeated suite membership.
//! A case name is not an execution trace or a unique query.
use super::*;

fn inventory(m: &Manifest) -> Result<Value> {
    let mut entries = BTreeMap::new();
    let mut suites = BTreeMap::new();
    for &workload in Workload::value_variants() {
        let cases = workload.queries(m)?;
        let mut ids = vec![];
        for case in cases {
            let entry = json!({"query":case.query,"sha256":sha(case.query.as_bytes()),"selectivity":case.selectivity});
            if let Some(previous) = entries.insert(case.id.clone(), entry.clone()) {
                ensure!(previous == entry, "Conflicting text for {}", case.id);
            }
            ensure!(!ids.contains(&case.id), "Repeated case within a suite");
            ids.push(case.id);
        }
        suites.insert(
            serde_json::to_value(workload)?.as_str().unwrap().to_owned(),
            ids,
        );
    }
    Ok(json!({"version":1,"suites":suites,"cases":entries,
        "terms":m.graphs[0].terms,"distributionTerms":m.distributions.iter().map(|d| &d.term).collect::<Vec<_>>(),
        "graphs":m.graphs.iter().map(|g| (&g.id, &g.fingerprint)).collect::<BTreeMap<_,_>>() }))
}

#[test]
fn query_path_catalog_matches_all_workloads() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("query-paths/catalog.json");
    if let Some(manifest) = std::env::var_os("GRAPHITE_PATH_MANIFEST") {
        let manifest = PathBuf::from(manifest);
        let m = read_manifest(&manifest)?;
        source_inputs(&manifest, &m.graphs)?;
        let actual = inventory(&m)?;
        if let Some(output) = std::env::var_os("GRAPHITE_PATH_EXPORT") {
            fs::File::create_new(output)?.write_all(&serde_json::to_vec_pretty(&actual)?)?;
        } else {
            ensure!(
                parse_json(&fs::read(path)?)? == actual,
                "Real64 inventory changed"
            );
        }
        return Ok(());
    }
    let pinned = parse_json(&fs::read(path)?)?;
    let mut m = crate::native::tests::fixture();
    m.graphs[0].terms = serde_json::from_value(pinned["terms"].clone())?;
    for (d, t) in m
        .distributions
        .iter_mut()
        .zip(pinned["distributionTerms"].as_array().unwrap())
    {
        d.term = t.as_str().unwrap().to_owned();
    }
    let actual = inventory(&m)?;
    assert_eq!(actual["suites"], pinned["suites"]);
    assert_eq!(actual["cases"], pinned["cases"]);
    assert_eq!(actual["version"], pinned["version"]);
    let graphs = pinned["graphs"].as_object().unwrap();
    assert_eq!(graphs.len(), GRAPH_COUNT);
    assert_eq!(
        graphs
            .values()
            .map(|v| v.as_str().unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
        GRAPH_COUNT
    );
    let trace =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("query-paths/dispatch.tsv"))?;
    let mut seen = BTreeSet::new();
    for line in trace.lines().skip(1) {
        let fields = line.split('\t').collect::<Vec<_>>();
        assert_eq!(fields.len(), 4);
        assert!(seen.insert(fields[0]));
        assert_eq!(fields[1], pinned["cases"][fields[0]]["sha256"]);
        assert!(fields[2].parse::<usize>().is_ok());
        assert!(!fields[3].is_empty());
    }
    assert_eq!(seen.len(), pinned["cases"].as_object().unwrap().len());
    Ok(())
}
