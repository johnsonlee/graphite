//! Join two fresh formal collections. Never look up a screening reference.
use super::*;
use cache::Entry;

pub(super) const REQUIRED: [Workload; 2] = [Workload::Regression, Workload::Complex];

pub(super) fn session<'a>(first: Option<&'a Entry>, dir: &'a Path) -> Result<&'a str> {
    if let Some(entry) = first {
        return Ok(&entry.run);
    }
    dir.file_name()
        .and_then(|s| s.to_str())
        .context("Missing session name")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    regression: Entry,
    complex: Entry,
}

pub(super) fn publish(runs: &Path, entries: Vec<Entry>) -> Result<()> {
    let [regression, complex]: [Entry; 2] = entries
        .try_into()
        .map_err(|_| anyhow::anyhow!("Require regression and complex together"))?;
    let pair = Pair {
        regression,
        complex,
    };
    pair.check(runs)?;
    let path = runs.join(format!("{}-query-pair.json", pair.regression.run));
    let mut temp = tempfile::NamedTempFile::new_in(runs)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), &pair)?;
    temp.persist_noclobber(&path)?;
    println!("{}", path.display());
    Ok(())
}

pub fn verify_pair(path: &Path) -> Result<()> {
    let pair: Pair = serde_json::from_slice(&fs::read(path)?)
        .context("Expected a query pair manifest, not a single workload report")?;
    pair.check(path.parent().context("Missing evidence directory")?)
}

impl Pair {
    fn check(&self, runs: &Path) -> Result<()> {
        let mut shared = None;
        let mut pending = Vec::new();
        for (entry, workload) in [&self.regression, &self.complex].into_iter().zip(REQUIRED) {
            let dir = entry.in_runs(runs)?;
            ensure!(
                !dir.join("failure.json").try_exists()? && Entry::record(&dir)? == *entry,
                "Missing, failed or changed {workload:?} evidence"
            );
            let mut plan = read(&dir.join("plan.json"))?;
            let report: Report = serde_json::from_slice(&fs::read(dir.join("report.json"))?)?;
            ensure!(
                plan["formal"] == true
                    && plan["diagnostic"] == false
                    && report.formal
                    && !report.diagnostic
                    && !report.performance_acceptance
                    && report.observed_refs["changed"] == false
                    && plan["pins"] == json!(report.pins)
                    && plan["querySession"] == self.regression.run
                    && plan["schedule"] == json!(schedule(true)),
                "Incomplete session or changed revisions for {workload:?}"
            );
            let cases = checked_cases(&dir, workload, &plan, &report)?;
            plan["settings"]["workload"].take();
            plan["settings"]["catalogSha256"].take();
            let inputs = (plan, file_sha(&dir.join("0-Main/fixture-seal.json"))?);
            if let Some(expected) = &shared {
                ensure!(expected == &inputs, "Different plans or graph inputs");
            } else {
                shared = Some(inputs);
            }
            for role in [Main, Stable] {
                let comparison = report
                    .comparisons
                    .get(&role)
                    .context("Missing comparison")?;
                let rows = comparison["metrics"]
                    .as_object()
                    .context("Missing metrics")?;
                ensure!(
                    metrics::resources_within_limits(comparison)
                        && rows.values().all(|m| m["comparable"] == true),
                    "{workload:?} vs {role:?}: over limit or incomparable"
                );
            }
            pending.push((dir, workload, report, cases));
        }
        // Check cheap cross-run invariants before reading the full request sets.
        for (dir, workload, report, cases) in pending.into_iter().rev() {
            check_blocks(&dir, workload, &report, &cases)?;
        }
        eprintln!("Regression and complex evidence complete. Review latency and other acceptance gates separately.");
        Ok(())
    }
}

fn checked_cases(
    dir: &Path,
    workload: Workload,
    plan: &Value,
    report: &Report,
) -> Result<Vec<Case>> {
    let settings = &plan["settings"];
    let queries = read(&dir.join("0-Main/queries.json"))?;
    let catalog: Vec<_> = queries
        .as_array()
        .context("Missing query catalog")?
        .iter()
        .map(|q| {
            Ok((
                q["id"].as_str().context("Missing case")?,
                q["query"].as_str().context("Missing query")?,
            ))
        })
        .collect::<Result<_>>()?;
    let expected = if matches!(workload, Workload::Regression) {
        super::super::super::CASE_COUNT
    } else {
        6
    };
    ensure!(
        settings["workload"] == json!(workload)
            && catalog.len() == expected
            && catalog
                .iter()
                .map(|(id, _)| id)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == expected
            && settings["catalogSha256"] == digest(&catalog)?,
        "Wrong workload or catalog for {workload:?}"
    );
    if matches!(workload, Workload::Complex) {
        ensure!(
            settings["catalogSha256"] == catalog_digest(&super::super::cases()?)?,
            "Expected stock complex queries"
        );
    }
    for (role, key) in [(Head, "head"), (Main, "main"), (Stable, "stable")] {
        let product = report.products.get(&role).context("Missing product")?;
        let planned = &plan["products"][key];
        ensure!(
            product.blocks.len() == BLOCKS.len()
                && planned["tree"] == product.tree
                && planned["sha256"] == product.sha256,
            "Missing blocks or changed {role:?} product"
        );
    }
    Ok(catalog
        .into_iter()
        .map(|(id, query)| Case {
            id: id.into(),
            query: query.into(),
            selectivity: String::new(),
        })
        .collect())
}

fn check_blocks(dir: &Path, workload: Workload, report: &Report, cases: &[Case]) -> Result<()> {
    let seal = file_sha(&dir.join("0-Main/fixture-seal.json"))?;
    let mut actual = BTreeMap::<Role, Vec<Metrics>>::new();
    for (block, role) in schedule(true) {
        let out = dir.join(format!("{block}-{role:?}"));
        let protocol = read(&out.join("protocol.json"))?;
        let config = &protocol["protocol"];
        ensure!(
            protocol["workload"] == json!(workload)
                && protocol["mode"] == "measure"
                && config["graphs"] == 64
                && config["cases"] == cases.len()
                && config["concurrency"] == 4
                && config["firstUsePerCase"] == 1
                && config["warmupPerCase"] == 2
                && config["pressurePerCase"] == workload.pressure(Mode::Measure),
            "Wrong protocol in {block}-{role:?}"
        );
        let mut arm = read(&out.join("base/arm.json"))?;
        let product = &report.products[&role];
        ensure!(
            arm["binarySha256"] == product.sha256
                && digest(&arm["oracle"])? == report.oracle_sha256
                && file_sha(&out.join("fixture-seal.json"))? == seal,
            "Arm input, oracle or binary changed"
        );
        arm["loading"]["wallMs"] = read(&out.join("base/load-only/ready.json"))?["wallMs"].take();
        let metrics = metrics::summarize(&arm, cases, workload)?;
        // Compare at the same JSON serialization boundary as the archived report.
        let saved: Metrics = serde_json::from_slice(&serde_json::to_vec(&metrics)?)?;
        ensure!(
            saved == product.blocks[block],
            "Different metrics in {block}-{role:?}"
        );
        actual.entry(role).or_default().push(metrics);
    }
    for role in [Main, Stable] {
        let rows = metrics::compare(&actual[&Head], &actual[&role])?;
        let saved: Value = serde_json::from_slice(&serde_json::to_vec(&rows)?)?;
        ensure!(
            saved == report.comparisons[&role],
            "Different comparison for {role:?}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Small arithmetic records only. No server or timing data.
    fn series(root: &Path, name: &str, workload: Workload) -> Result<PathBuf> {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("0-Main"))?;

        let queries: Vec<Value> = match workload {
            Workload::Regression => (0..73)
                .map(|i| json!({"id":format!("case-{i}"),"query":"q"}))
                .collect(),
            _ => serde_json::from_str(include_str!("../../../complex_aggregation_queries.json"))?,
        };
        let cases: Vec<_> = queries
            .iter()
            .map(|q| Case {
                id: q["id"].as_str().unwrap().into(),
                query: q["query"].as_str().unwrap().into(),
                selectivity: String::new(),
            })
            .collect();
        let ids: std::collections::BTreeSet<_> = (0..64).map(|x| x.to_string()).collect();
        let mut samples = vec![];
        for (stage, repeats) in [
            ("first-use", 1),
            ("warmup", 2),
            ("pressure", workload.pressure(Mode::Measure)),
        ] {
            for seq in 0..cases.len() * repeats {
                let i = seq % cases.len();
                samples.push(json!({"sequence":seq,"stage":stage,"caseIndex":i,"case":cases[i].id,
                    "querySha256":sha(cases[i].query.as_bytes()),"graphIds":ids,"passed":true,"requestMs":101,"endNs":110000000}));
            }
        }
        let snap = |n| json!({"userSeconds":n,"systemSeconds":n});
        let lifetime = json!({"kernelPeakRssBytes":1000,"cpuSeconds":100});
        let arm = json!({"binarySha256":"binary","complete":true,"errors":[],"oracle":vec![json!({});cases.len()],"samples":samples,
            "loading":{"wallMs":10,"ready":snap(1),"lifetime":lifetime},"queryReady":snap(1),
            "afterFirstUse":snap(2),"queryLifecycle":lifetime,
            "pressure":{"before":snap(4),"after":snap(7),"wallMs":6000}});
        let oracle = digest(&arm["oracle"])?;
        let blocks = vec![metrics::summarize(&arm, &cases, workload)?; 6];
        let bytes = serde_json::to_vec(&arm)?;
        for (block, role) in schedule(true) {
            let out = dir.join(format!("{block}-{role:?}"));
            fs::create_dir_all(out.join("base/load-only"))?;
            write_json(
                &out.join("protocol.json"),
                &json!({"workload":workload,"mode":"measure",
                "protocol":{"graphs":64,"cases":cases.len(),"concurrency":4,"firstUsePerCase":1,
                "warmupPerCase":2,"pressurePerCase":workload.pressure(Mode::Measure)}}),
            )?;
            fs::write(out.join("base/arm.json"), &bytes)?;
            write_json(
                &out.join("base/load-only/ready.json"),
                &json!({"wallMs":10}),
            )?;
            write_json(&out.join("fixture-seal.json"), &json!(["same"]))?;
        }
        let comparison = metrics::compare(&blocks, &blocks)?;
        let pins = json!({"head":"candidate","mergeBase":"base","candidate":"candidate","tree":"tree","main":"base","stable":"stable","tag":"v1"});
        let products = json!({"main":{"tree":"a","sha256":"binary","blocks":[]},
            "stable":{"tree":"b","sha256":"binary","blocks":[]},"head":{"tree":"tree","sha256":"binary","blocks":[]}});
        let catalog = digest(
            &queries
                .iter()
                .map(|q| (&q["id"], &q["query"]))
                .collect::<Vec<_>>(),
        )?;
        write_json(
            &dir.join("plan.json"),
            &json!({"formal":true,"diagnostic":false,"querySession":"run-reg","pins":pins,"products":products,"schedule":schedule(true),
            "settings":{"environment":"same","workload":workload,"catalogSha256":catalog}}),
        )?;
        let mut actual = products;
        for p in actual.as_object_mut().unwrap().values_mut() {
            p["blocks"] = json!(blocks);
        }
        write_json(
            &dir.join("report.json"),
            &json!({"formal":true,"diagnostic":false,"performanceAcceptance":false,"identity":"id","oracleSha256":oracle,
            "pins":pins,"products":actual,"observedRefs":{"changed":false},"comparisons":{"main":comparison,"stable":comparison}}),
        )?;
        write_json(&dir.join("0-Main/queries.json"), &json!(queries))?;

        Ok(dir)
    }

    #[test]
    fn retained_pair_requires_both_sealed_directories() -> Result<()> {
        let root = tempfile::tempdir()?;
        let runs = root.path();
        let reg = series(runs, "run-reg", Workload::Regression)?;
        let cx = series(runs, "run-cx", Workload::Complex)?;
        let r = Entry::record(&reg)?;
        let c = Entry::record(&cx)?;
        let manifest = runs.join("run-reg-query-pair.json");
        assert!(verify_pair(&reg.join("report.json")).is_err());
        assert!(publish(runs, vec![r.clone()]).is_err());
        assert!(publish(runs, vec![r.clone(), r.clone()]).is_err());
        assert!(publish(runs, vec![c.clone(), r.clone()]).is_err());
        assert!(!manifest.exists());
        publish(runs, vec![r, c])?;
        verify_pair(&manifest)?;
        fs::write(cx.join("0-Main/queries.json"), b"[]")?;
        assert!(verify_pair(&manifest)
            .unwrap_err()
            .to_string()
            .contains("changed Complex"));
        Ok(())
    }

    #[test]
    fn unmatched_or_failed_runs_cannot_publish_even_with_fresh_seals() -> Result<()> {
        let root = tempfile::tempdir()?;
        let runs = root.path();
        let reg = series(runs, "run-reg", Workload::Regression)?;
        let cx = series(runs, "run-cx", Workload::Complex)?;
        let r = Entry::record(&reg)?;
        for (file, key, value) in [
            ("report.json", "/diagnostic", json!(true)),
            ("plan.json", "/diagnostic", json!(true)),
            ("plan.json", "/formal", json!(false)),
            ("report.json", "/formal", json!(false)),
            ("plan.json", "/querySession", json!("run-other")),
            ("plan.json", "/settings/workload", json!("mixed")),
            ("plan.json", "/settings/environment", json!("other")),
            ("plan.json", "/pins/main", json!("wrong")),
            ("plan.json", "/schedule", json!([])),
            ("report.json", "/observedRefs/changed", json!(true)),
            ("report.json", "/products/stable/blocks", json!([])),
            (
                "report.json",
                "/comparisons/main/metrics/loading.ready.cpuSeconds/over5Percent",
                json!(true),
            ),
            (
                "report.json",
                "/comparisons/stable/metrics/query.lifetime.peakRssBytes/comparable",
                json!(false),
            ),
            ("0-Main/protocol.json", "/protocol/concurrency", json!(1)),
            ("0-Main/queries.json", "/0/query", json!("different")),
            ("0-Main/fixture-seal.json", "/0", json!("other")),
        ] {
            let path = cx.join(file);
            let original = read(&path)?;
            let mut altered = original.clone();
            *altered.pointer_mut(key).unwrap() = value;
            write_json(&path, &altered)?;
            assert!(
                publish(runs, vec![r.clone(), Entry::record(&cx)?]).is_err(),
                "{file}:{key}"
            );
            write_json(&path, &original)?;
        }
        let last = cx.join("5-Head/base/arm.json");
        let original = read(&last)?;
        for failed in [true, false] {
            let mut partial = original.clone();
            if failed {
                partial["samples"][0]["passed"] = json!(false);
            } else {
                partial["samples"].as_array_mut().unwrap().pop();
            }
            write_json(&last, &partial)?;
            let err = publish(runs, vec![r.clone(), Entry::record(&cx)?]).unwrap_err();
            assert!(
                err.to_string().contains(if failed {
                    "Invalid first-use"
                } else {
                    "Incomplete pressure"
                }),
                "{err}"
            );
        }
        fs::rename(&last, cx.join("outside-arm"))?;
        assert!(publish(runs, vec![r.clone(), Entry::record(&cx)?]).is_err());
        write_json(&cx.join("failure.json"), &json!({"complete":false}))?;
        assert!(publish(runs, vec![r, Entry::record(&cx)?]).is_err());
        assert!(!runs.join("run-reg-query-pair.json").exists());
        Ok(())
    }
}
