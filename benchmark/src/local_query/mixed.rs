//! A separate fixed mix. Never substitute it for the 73-case regression gate.
use super::*;

pub(super) fn cases(manifest: &Manifest) -> Result<Vec<Case>> {
    let regular = catalog(manifest)?;
    let take = |id: &str| {
        regular
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .with_context(|| format!("Missing {id}"))
    };
    let analytical = |id: &str, query: &str| Case {
        id: id.into(),
        query: query.into(),
        selectivity: "mixed".into(),
    };
    Ok(vec![
        analytical("mixed-fanout", "MATCH (a:StringConstant)-[:DATAFLOW]->(b) WITH a.graphId AS graph, a AS source, count(*) AS degree RETURN graph, max(degree) AS fanout ORDER BY graph LIMIT 100"),
        take("shape-count-all")?,
        analytical("mixed-deep", "MATCH (s:StringConstant)-[:DATAFLOW*3..5]->(n) WHERE s.value CONTAINS 'http' RETURN s.graphId AS graph, count(*) AS paths ORDER BY graph LIMIT 100"),
        take("dense/global-wide-four-properties")?,
        analytical("mixed-skew", "MATCH (n:CallSite) RETURN n.callee_class AS target, count(*) AS calls ORDER BY calls DESC, target LIMIT 20"),
        take("zero/global-wide-four-properties")?,
        take("localized-late/global-wide-four-properties")?,
        take("targeted/global-wide-four-properties")?,
    ])
}

// Expectations come from an untimed storage walk, not a second HTTP replay.
fn expected_rows() -> Result<BTreeMap<String, Value>> {
    #[derive(Deserialize)]
    struct Facts {
        fanout: BTreeMap<String, u64>,
        deep: BTreeMap<String, u64>,
        skew: Vec<(String, (u64, Vec<String>))>,
    }
    let facts: Facts = serde_json::from_str(include_str!("../../query-paths/oracle.json"))?;
    let by_graph = |counts: BTreeMap<String, u64>, field: &str| {
        Value::Array(counts.into_iter().map(|(graph, count)| {
            json!({"graph":graph, (field):count, "$metadata":{"graphIds":[graph]}})
        }).collect())
    };
    let skew = facts.skew.into_iter().map(|(target,(calls,graphs))| {
        json!({"target":target,"calls":calls,"$metadata":{"graphIds":graphs}})
    }).collect();
    Ok(BTreeMap::from([
        ("mixed-fanout".into(), by_graph(facts.fanout, "fanout")),
        ("mixed-deep".into(), by_graph(facts.deep, "paths")),
        ("mixed-skew".into(), Value::Array(skew)),
    ]))
}

pub(super) fn validate(cases: &[Case], bodies: &[Value]) -> Result<()> {
    ensure!(
        cases.len() == bodies.len(),
        "Incomplete mixed first-use responses"
    );
    let mut expected = expected_rows()?;
    for (case, body) in cases.iter().zip(bodies) {
        if let Some(rows) = expected.remove(&case.id) {
            ensure!(
                body["rows"] == rows,
                "Storage oracle mismatch for {}",
                case.id
            );
        }
    }
    ensure!(expected.is_empty(), "Missing mixed storage checks");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_oracle_rejects_wrong_values_order_and_provenance() {
        let mix = cases(&crate::native::tests::fixture()).unwrap();
        let rows = expected_rows().unwrap();
        let bodies: Vec<_> = mix
            .iter()
            .map(|case| json!({"rows":rows.get(&case.id)}))
            .collect();
        validate(&mix, &bodies).unwrap();
        for index in [0, 2, 4] {
            let mut wrong = bodies.clone();
            wrong[index]["rows"].as_array_mut().unwrap().swap(0, 1);
            assert!(validate(&mix, &wrong).is_err());
        }
        let mut wrong = bodies.clone();
        wrong[0]["rows"][0]["fanout"] = json!(0);
        assert!(validate(&mix, &wrong).is_err());
        let mut wrong = bodies;
        wrong[4]["rows"][0]["$metadata"]["graphIds"] = json!([]);
        assert!(validate(&mix, &wrong).is_err());
    }

    #[test]
    fn mixed_queries_keep_expensive_and_control_cases_in_each_round() {
        let m = crate::native::tests::fixture();
        let mix = cases(&m).unwrap();
        assert_eq!(mix.len(), 8);
        assert_eq!(mix.iter().map(|c| &c.id).collect::<BTreeSet<_>>().len(), 8);
        assert!(mix[0].query.contains("max(degree) AS fanout"));
        assert_eq!(mix[1].query, "MATCH (n) RETURN count(*)");
        assert!(mix[2].query.contains("DATAFLOW*3..5"));
        assert!(mix[4]
            .query
            .ends_with("ORDER BY calls DESC, target LIMIT 20"));
        assert_eq!(
            mix.iter()
                .map(|c| c.selectivity.as_str())
                .collect::<Vec<_>>(),
            [
                "mixed",
                "catalog",
                "mixed",
                "dense",
                "mixed",
                "zero",
                "localized-late",
                "targeted"
            ]
        );
        assert_eq!(
            stage_tasks(mix.len(), 2),
            (0..8).chain(0..8).collect::<Vec<_>>()
        );
    }
}
