//! Summarize whole arms. Never pool requests from different cases or select
//! only the blocks in which both revisions qualified for isolated sampling.
use super::super::{
    fixed_isolated_tasks, isolated_tasks, percentile, resources, sha, stage_tasks, Case, Mode,
    Workload, GRAPH_COUNT, ISOLATED_PER_CASE, ISOLATED_THRESHOLD_MS, WARMUP_PER_CASE,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Metrics(BTreeMap<String, f64>);

const RESOURCES: &[&str] = &[
    "loading.ready.cpuSeconds",
    "loading.lifetime.cpuSeconds",
    "loading.lifetime.peakRssBytes",
    "first-use.cpuSeconds",
    "warmup.cpuSeconds",
    "pressure.cpuSeconds",
    "query.lifetime.cpuSeconds",
    "query.lifetime.peakRssBytes",
];

fn number(value: &Value, name: &str) -> Result<f64> {
    value[name]
        .as_f64()
        .filter(|n| *n >= 0.0 && n.is_finite())
        .with_context(|| format!("Missing or invalid {name}"))
}

pub(super) fn summarize(
    arm: &Value,
    cases: &[Case],
    workload: Workload,
    protocol: &Value,
) -> Result<Metrics> {
    ensure!(
        arm["complete"] == true
            && arm["errors"] == json!([])
            && !cases.is_empty()
            && arm["oracle"]
                .as_array()
                .is_some_and(|a| a.len() == cases.len() && a.iter().all(Value::is_object)),
        "Incomplete arm or oracle"
    );
    let samples = arm["samples"].as_array().context("Missing samples")?;
    let ids = &samples.first().context("Empty arm")?["graphIds"];
    let scope: BTreeSet<String> = serde_json::from_value(ids.clone())?;
    ensure!(
        scope.len() == GRAPH_COUNT && *ids == json!(scope),
        "Expected all 64 graphs"
    );
    let isolated = if matches!(workload, Workload::Regression) {
        ensure!(
            protocol["isolatedPerCase"] == ISOLATED_PER_CASE,
            "Invalid isolated count"
        );
        // The child controller comes from pinned main. During the transition
        // it can still declare the former adaptive protocol. Never infer a
        // protocol from which requests happen to be present.
        match protocol.get("isolatedThresholdMs") {
            Some(Value::Null) => fixed_isolated_tasks(cases.len()),
            Some(ms) if ms.as_f64() == Some(ISOLATED_THRESHOLD_MS) => {
                isolated_tasks(cases, samples)
            }
            _ => anyhow::bail!("Unknown isolated sampling protocol"),
        }
    } else {
        Vec::new()
    };
    let hashes: Vec<_> = cases.iter().map(|c| sha(c.query.as_bytes())).collect();
    let mut metrics = BTreeMap::new();
    let mut remaining = samples.as_slice();
    let mut through_first_ns = 0;
    for (stage, tasks) in [
        ("first-use", stage_tasks(cases.len(), 1)),
        ("warmup", stage_tasks(cases.len(), WARMUP_PER_CASE)),
        (
            "pressure",
            stage_tasks(cases.len(), workload.pressure(Mode::Measure)),
        ),
        ("isolated", isolated),
    ] {
        // Concurrent workers append records in completion order.
        let (stage_rows, rest) = remaining
            .split_at_checked(tasks.len())
            .with_context(|| format!("Incomplete {stage}"))?;
        remaining = rest;
        let mut durations = vec![Vec::new(); cases.len()];
        let mut seen = BTreeSet::new();
        for row in stage_rows {
            let seq = row["sequence"].as_u64().context("Missing sequence")? as usize;
            let &i = tasks.get(seq).context("Unexpected task")?;
            ensure!(
                row["stage"] == stage
                    && seen.insert(seq)
                    && row["passed"] == true
                    && row["caseIndex"] == i
                    && row["case"] == cases[i].id
                    && row["querySha256"] == hashes[i]
                    && row["graphIds"] == *ids,
                "Invalid {stage} request {seq}"
            );
            durations[i].push(number(row, "requestMs")?);
            if stage == "first-use" {
                through_first_ns =
                    through_first_ns.max(row["endNs"].as_u64().context("Missing first-use end")?);
            }
        }
        for (case, times) in cases.iter().zip(durations) {
            let key = format!("{stage}.{}", case.id);
            if stage == "first-use" {
                metrics.insert(format!("{key}.requestMs"), times[0]);
            } else if stage != "warmup" && !times.is_empty() {
                for p in [50, 95] {
                    metrics.insert(
                        format!("{key}.p{p}Ms"),
                        percentile(&times, f64::from(p) / 100.).context("No requests")?,
                    );
                }
            }
        }
    }
    ensure!(remaining.is_empty(), "Unexpected extra requests");

    let loading = &arm["loading"];
    let ready = &loading["ready"];
    metrics.insert("loading.wallMs".into(), number(loading, "wallMs")?);
    metrics.insert(
        "loading.ready.cpuSeconds".into(),
        number(ready, "userSeconds")? + number(ready, "systemSeconds")?,
    );
    metrics.insert(
        "throughFirstUse.wallMs".into(),
        through_first_ns as f64 / 1e6,
    );
    for (stage, before, after) in [
        ("first-use", &arm["queryReady"], &arm["afterFirstUse"]),
        ("warmup", &arm["afterFirstUse"], &arm["pressure"]["before"]),
        (
            "pressure",
            &arm["pressure"]["before"],
            &arm["pressure"]["after"],
        ),
    ] {
        metrics.insert(
            format!("{stage}.cpuSeconds"),
            resources::cpu_delta(before, after)?,
        );
    }
    metrics.insert(
        "pressure.wallMs".into(),
        number(&arm["pressure"], "wallMs")?,
    );
    for (stage, lifetime) in [
        ("loading.lifetime", &loading["lifetime"]),
        ("query.lifetime", &arm["queryLifecycle"]),
    ] {
        let peak = number(lifetime, "kernelPeakRssBytes")?;
        ensure!(peak > 0., "Missing {stage} peak RSS");
        metrics.insert(format!("{stage}.peakRssBytes"), peak);
        metrics.insert(
            format!("{stage}.cpuSeconds"),
            number(lifetime, "cpuSeconds")?,
        );
    }
    Ok(Metrics(metrics))
}

pub(super) fn compare(head: &[Metrics], baseline: &[Metrics]) -> Result<Value> {
    let paired = head.len() == baseline.len() && head.len() > 1;
    ensure!(
        paired || head.len() == 1 && !baseline.is_empty(),
        "Invalid block counts"
    );
    let all = head.iter().chain(baseline);
    let keys: BTreeSet<_> = all.clone().flat_map(|arm| arm.0.keys()).collect();
    let same_work = all.clone().all(|arm| arm.0.len() == keys.len());
    let mut rows = BTreeMap::new();
    for key in keys {
        let values = |arms: &[Metrics]| {
            arms.iter()
                .map(|a| a.0.get(key).copied())
                .collect::<Vec<_>>()
        };
        let (b, h) = (values(baseline), values(head));
        let complete = b.iter().chain(&h).all(Option::is_some);
        ensure!(
            complete || key.starts_with("isolated."),
            "Missing required metric {key}"
        );
        // Changing isolated tasks changes the process lifetime, even if
        // pressure itself and the load-only process remain comparable.
        if !complete || (!same_work && key.starts_with("query.lifetime.")) {
            rows.insert(key, json!({"comparable":false,"baseline":b,"head":h,"reason":"different isolated samples"}));
            continue;
        }
        let mean = |v: &[Option<f64>]| v.iter().flatten().sum::<f64>() / v.len() as f64;
        let (base, candidate) = (mean(&b), mean(&h));
        let delta = candidate - base;
        let percent = if base > 0. {
            Some(100. * delta / base)
        } else {
            None
        };
        let mut row = json!({"comparable":true,"baseline":b,"head":h,"baselineMean":base,"headMean":candidate,
            "delta":delta,"deltaPercent":percent});
        let resource = RESOURCES.contains(&key.as_str());
        if resource {
            row["over5Percent"] = json!(candidate > 1.05 * base);
        }
        if paired {
            let pairs = h.iter().flatten().zip(b.iter().flatten());
            let deltas: Vec<_> = pairs.clone().map(|(h, b)| h - b).collect();
            row["pairedDeltaMin"] = json!(deltas.iter().copied().reduce(f64::min));
            row["pairedDeltaMax"] = json!(deltas.iter().copied().reduce(f64::max));
            row["pairedDeltas"] = json!(deltas);
            if resource {
                row["over5PercentByPair"] =
                    json!(pairs.map(|(h, b)| *h > 1.05 * b).collect::<Vec<_>>());
            }
        }
        rows.insert(key, row);
    }
    Ok(json!({"paired":paired,"metrics":rows}))
}

/// Promotion requires a complete paired series. Screenings never qualify.
pub(super) fn resources_within_limits(comparison: &Value) -> bool {
    comparison["paired"] == true
        && RESOURCES.iter().all(|&key| {
            let row = &comparison["metrics"][key];
            row["comparable"] == true && row["over5Percent"] == false
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Deterministic records for correctness of the arithmetic and integrity
    // checks. These are never submitted to a server or used as measurements.
    fn records() -> (Value, Vec<Case>) {
        let case = Case {
            id: "a".into(),
            query: "q".into(),
            selectivity: String::new(),
        };
        let ids: BTreeSet<_> = (0..64).map(|i| i.to_string()).collect();
        let mut samples = Vec::new();
        for (stage, count) in [
            ("first-use", 1),
            ("warmup", 2),
            ("pressure", 20),
            ("isolated", 40),
        ] {
            for seq in (0..count).rev() {
                samples.push(
                    json!({"stage":stage,"sequence":seq,"caseIndex":0,"case":"a",
                    "querySha256":sha(b"q"),"graphIds":ids,"passed":true,
                    "requestMs":seq+1,"endNs":42000000}),
                );
            }
        }
        let snapshot = |n: i32| json!({"userSeconds":n,"systemSeconds":n});
        let lifetime = json!({"kernelPeakRssBytes":1000,"cpuSeconds":100});
        let arm = json!({"complete":true,"errors":[],"oracle":[{}],"samples":samples,
            "loading":{"wallMs":10,"ready":snapshot(1),"lifetime":lifetime},
            "queryReady":snapshot(1),"afterFirstUse":snapshot(2),"queryLifecycle":lifetime,
            "pressure":{"before":snapshot(4),"after":snapshot(7),"wallMs":6000}});
        (arm, vec![case])
    }

    fn fixed(arm: &Value, cases: &[Case]) -> Result<Metrics> {
        summarize(
            arm,
            cases,
            Workload::Regression,
            &json!({"isolatedPerCase":40,"isolatedThresholdMs":null}),
        )
    }

    #[test]
    fn regression_requires_every_isolated_case_on_both_sides_of_the_old_cutoff() -> Result<()> {
        let tasks = fixed_isolated_tasks(73);
        assert_eq!(tasks.len(), 73 * 40);
        for (case, group) in tasks.as_chunks::<40>().0.iter().enumerate() {
            assert_eq!(group, &[case; 40]);
        }
        let old = json!({"isolatedPerCase":40,"isolatedThresholdMs":100});
        for ms in [99, 100, 105] {
            let (mut arm, cases) = records();
            for row in arm["samples"].as_array_mut().unwrap() {
                if row["stage"] == "pressure" {
                    row["requestMs"] = json!(ms);
                }
            }
            let metrics = fixed(&arm, &cases)?.0;
            assert_eq!(metrics["pressure.a.p50Ms"], f64::from(ms));
            assert_eq!(metrics["isolated.a.p95Ms"], 38.);
            assert_eq!(
                summarize(&arm, &cases, Workload::Regression, &old).is_ok(),
                ms < 100
            );
            arm["samples"]
                .as_array_mut()
                .unwrap()
                .retain(|r| r["stage"] != "isolated");
            assert!(fixed(&arm, &cases).is_err());
            assert_eq!(
                summarize(&arm, &cases, Workload::Regression, &old).is_ok(),
                ms >= 100
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_missing_or_unrecognized_isolation_rules() {
        let (arm, cases) = records();
        for protocol in [
            json!({"isolatedPerCase":40}),
            json!({"isolatedPerCase":40,"isolatedThresholdMs":105}),
            json!({"isolatedPerCase":39,"isolatedThresholdMs":null}),
        ] {
            assert!(summarize(&arm, &cases, Workload::Regression, &protocol).is_err());
        }
    }

    #[test]
    fn validates_exact_tasks_and_summarizes_per_stage() -> Result<()> {
        let (mut arm, cases) = records();
        let metrics = fixed(&arm, &cases)?.0;
        assert_eq!(metrics["pressure.a.p50Ms"], 10.);
        assert_eq!(metrics["pressure.a.p95Ms"], 19.);
        assert_eq!(metrics["isolated.a.p95Ms"], 38.);
        assert_eq!(metrics["throughFirstUse.wallMs"], 42.);
        assert_eq!(metrics["first-use.a.requestMs"], 1.);
        assert_eq!(metrics["pressure.cpuSeconds"], 6.);
        for (pointer, invalid) in [
            ("/samples/0/graphIds", json!(["only-one"])),
            ("/samples/1/passed", json!(false)),
            ("/samples/3/sequence", json!(0)),
            ("/samples/4/requestMs", Value::Null),
            ("/queryLifecycle/kernelPeakRssBytes", Value::Null),
        ] {
            let mut bad = arm.clone();
            *bad.pointer_mut(pointer).unwrap() = invalid;
            assert!(fixed(&bad, &cases).is_err(), "{pointer}");
        }
        arm["samples"].as_array_mut().unwrap().pop();
        assert!(fixed(&arm, &cases).is_err());
        Ok(())
    }

    #[test]
    fn comparisons_do_not_offset_limits_or_pair_daily_results() -> Result<()> {
        let (arm, cases) = records();
        let base = vec![fixed(&arm, &cases)?; 3];
        let mut head = base.clone();
        for (block, value) in head.iter_mut().zip([18., 19., 23.]) {
            block.0.insert("pressure.a.p95Ms".into(), value);
            block.0.insert("query.lifetime.cpuSeconds".into(), 90.);
            block
                .0
                .insert("loading.lifetime.peakRssBytes".into(), 1050.);
        }
        let report = compare(&head, &base)?;
        assert!(resources_within_limits(&report));
        let p95 = &report["metrics"]["pressure.a.p95Ms"];
        assert_eq!(p95["delta"], 1.);
        assert_eq!(p95["pairedDeltas"], json!([-1., 0., 4.]));
        let daily = compare(&head[..1], &base)?;
        assert!(!resources_within_limits(&daily));
        assert!(daily["metrics"]["pressure.a.p95Ms"]
            .get("pairedDeltas")
            .is_none());
        head[0]
            .0
            .insert("loading.lifetime.peakRssBytes".into(), 1051.);
        assert!(!resources_within_limits(&compare(&head, &base)?));
        Ok(())
    }

    #[test]
    fn zero_reference_preserves_absolute_change_and_has_no_percentage() -> Result<()> {
        let cpu = |n| Metrics(BTreeMap::from([("pressure.cpuSeconds".into(), n)]));
        let comparison = compare(&[cpu(1.), cpu(2.)], &[cpu(0.), cpu(0.)])?;
        let row = &comparison["metrics"]["pressure.cpuSeconds"];
        assert_eq!(row["delta"], 1.5);
        assert_eq!(row.get("deltaPercent"), Some(&Value::Null));
        assert_eq!(row["over5Percent"], true);
        Ok(())
    }

    #[test]
    fn different_isolation_sets_preclude_lifetime_and_isolated_deltas() -> Result<()> {
        let (arm, cases) = records();
        let fast = fixed(&arm, &cases)?;
        let mut slow = fast.clone();
        slow.0.retain(|key, _| !key.starts_with("isolated."));
        slow.0.insert("pressure.a.p50Ms".into(), 100.);
        let report = compare(&[slow, fast.clone()], &[fast.clone(), fast])?;
        assert!(!resources_within_limits(&report));
        for key in ["isolated.a.p95Ms", "query.lifetime.peakRssBytes"] {
            assert_eq!(report["metrics"][key]["comparable"], false);
            assert!(report["metrics"][key].get("delta").is_none());
        }
        assert_eq!(report["metrics"]["pressure.a.p50Ms"]["delta"], 45.);
        Ok(())
    }
}
