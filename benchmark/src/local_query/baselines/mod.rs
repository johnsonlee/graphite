//! Local real64 baseline management. Only the trusted main controller measures
//! products. CI separately verifies exported evidence.
use super::{file_sha, read_manifest, sha, source_inputs, write_json, Case, Mode, Workload};
use anyhow::{ensure, Context, Result};
use metrics::Metrics;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use source::Pins;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

mod build;
mod cache;
mod metrics;
mod pair;
pub use pair::verify_pair;
mod source;

#[derive(Clone, Debug, clap::Args)]
pub struct Args {
    /// Existing trusted 64-graph manifest, with fixture-provenance.tsv alongside.
    #[arg(long)]
    manifest: PathBuf,
    #[arg(long, value_enum, default_value = "regression")]
    workload: Workload,
    /// Identify fixed runner conditions including power policy and background load.
    #[arg(long)]
    conditions: String,
    /// Collect both regression and stock complex in one fresh formal session.
    #[arg(long, conflicts_with_all = ["workload", "diagnostic"])]
    formal: bool,
    /// Collect six fresh permutations for one explicit workload, for diagnosis only.
    #[arg(long, requires = "workload")]
    diagnostic: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    Main,
    Stable,
    Head,
}
use Role::*;

impl Role {
    fn revision(self, p: &Pins) -> &str {
        match self {
            Main => &p.main,
            Stable => &p.stable,
            Head => &p.candidate,
        }
    }
}

const BLOCKS: [[Role; 3]; 6] = [
    [Main, Stable, Head],
    [Head, Stable, Main],
    [Stable, Head, Main],
    [Main, Head, Stable],
    [Head, Main, Stable],
    [Stable, Main, Head],
];

fn schedule(formal: bool) -> Vec<(usize, Role)> {
    if !formal {
        return vec![(0, Head)];
    }
    BLOCKS
        .iter()
        .enumerate()
        .flat_map(|(i, order)| order.iter().map(move |&r| (i, r)))
        .collect()
}

fn digest(value: &impl Serialize) -> Result<String> {
    Ok(sha(&serde_json::to_vec(value)?))
}

fn read(path: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(path)?).with_context(|| format!("read {}", path.display()))
}

#[derive(Debug, Serialize, Deserialize)]
struct Product {
    tree: String,
    sha256: String,
    blocks: Vec<Metrics>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    pins: Pins,
    #[serde(default)]
    observed_refs: Value,
    formal: bool,
    // Older screening archives predate the single-workload diagnostic flag.
    #[serde(default)]
    diagnostic: bool,
    performance_acceptance: bool,
    identity: String,
    oracle_sha256: String,
    products: BTreeMap<Role, Product>,
    comparisons: BTreeMap<Role, Value>,
}

/// Launch exactly the existing trusted protocol, including its per-arm fixture
/// seal, readiness probes, complete typed responses and first-use checks.
fn measure(controller: &Path, product: &Path, args: &Args, out: &Path) -> Result<Value> {
    let status = std::process::Command::new(controller)
        .args(["local-query", "--mode", "measure", "--workload"])
        .arg(
            serde_json::to_value(args.workload)?
                .as_str()
                .context("workload")?,
        )
        .arg("--manifest")
        .arg(args.manifest.canonicalize()?)
        .arg("--base")
        .arg(product)
        .arg("--output")
        .arg(out)
        .status()?;
    ensure!(
        status.success() && !crate::process::is_cancelled(),
        "Incomplete arm in {}",
        out.display()
    );
    let mut report = read(&out.join("report.json"))?;
    ensure!(
        report["complete"] == true
            && report["errors"] == json!([])
            && report["mode"] == json!(Mode::Measure)
            && report["workload"] == json!(args.workload),
        "Trusted controller returned an incomplete or different workload"
    );
    report["arms"]["base"]["loading"]["wallMs"] =
        read(&out.join("base/load-only/ready.json"))?["wallMs"].take();
    Ok(report)
}

fn collect(
    args: &Args,
    dir: &Path,
    builds: &Path,
    pins: Pins,
    environment: &Value,
    session: Option<&str>,
) -> Result<Report> {
    let manifest = read_manifest(&args.manifest)?;
    let provenance = source_inputs(&args.manifest, &manifest.graphs)?;
    let cases = args.workload.queries(&manifest)?;
    let paired = args.formal || args.diagnostic;
    let plan = schedule(paired);
    let controller = build::binary(builds, &source::tree(&pins.main)?, true)?;
    let mut binaries = BTreeMap::new();
    let mut products = BTreeMap::new();
    for role in [Head, Main, Stable] {
        if !paired && role != Head {
            continue;
        }
        let tree = source::tree(role.revision(&pins))?;
        let binary = build::binary(builds, &tree, false)?;
        products.insert(
            role,
            Product {
                tree,
                sha256: file_sha(&binary)?,
                blocks: vec![],
            },
        );
        binaries.insert(role, binary);
    }
    let controller_sha = file_sha(&controller)?;
    let settings = json!({
        "environment":environment, "conditions":args.conditions, "controllerSha256":controller_sha,
        "workload":args.workload, "manifestSha256":file_sha(&args.manifest)?,
        "catalogSha256":catalog_digest(&cases)?, "sourceInputs":provenance,
        "aggregate":"nearest-rank per case then equal block means and paired difference ranges; keep every sample",
        "resources":"user + system CPU and kernel peak RSS evaluated separately by operation",
        "cache":"fresh processes, file hash before every arm, filesystem residency uncontrolled",
    });
    write_json(
        &dir.join("plan.json"),
        &json!({"pins":pins, "products":products,
        "querySession":session, "settings":settings, "schedule":plan, "formal":args.formal,
        "diagnostic":args.diagnostic, "performanceAcceptance":false}),
    )?;
    let mut report = Report {
        pins,
        observed_refs: Value::Null,
        formal: args.formal,
        diagnostic: args.diagnostic,
        performance_acceptance: false,
        identity: String::new(),
        oracle_sha256: String::new(),
        products,
        comparisons: BTreeMap::new(),
    };
    for (block, role) in plan {
        ensure!(!crate::process::is_cancelled(), "Cancelled");
        let out = dir.join(format!("{block}-{role:?}"));
        eprintln!("Recording {}", out.display());
        ensure!(
            file_sha(&controller)? == controller_sha,
            "Trusted controller changed"
        );
        let raw = measure(&controller, &binaries[&role], args, &out)?;
        for key in ["catalogSha256", "manifestSha256", "sourceInputs"] {
            ensure!(raw[key] == settings[key], "Input drift in {key}");
        }
        let identity = digest(&(
            &settings,
            &raw["protocol"],
            file_sha(&out.join("fixture-seal.json"))?,
        ))?;
        let arm = &raw["arms"]["base"];
        let oracle = digest(&arm["oracle"])?;
        if report.identity.is_empty() {
            report.identity = identity.clone();
            report.oracle_sha256 = oracle.clone();
        }
        ensure!(report.identity == identity, "Fixture or protocol drift");
        ensure!(
            report.oracle_sha256 == oracle,
            "Typed responses differ across arms"
        );
        let product = report.products.get_mut(&role).context("Unknown product")?;
        ensure!(
            arm["binarySha256"] == product.sha256,
            "Product binary changed"
        );
        product
            .blocks
            .push(metrics::summarize(arm, &cases, args.workload)?);
    }
    ensure!(
        build::environment()? == *environment && file_sha(&controller)? == controller_sha,
        "Runner or controller changed"
    );
    if paired {
        for role in [Main, Stable] {
            let rows = metrics::compare(
                &report.products[&Head].blocks,
                &report.products[&role].blocks,
            )?;
            report.comparisons.insert(role, rows);
        }
    }
    Ok(report)
}

fn catalog_digest(cases: &[Case]) -> Result<String> {
    digest(&cases.iter().map(|c| (&c.id, &c.query)).collect::<Vec<_>>())
}

pub fn run(args: &Args) -> Result<()> {
    ensure!(
        !args.conditions.trim().is_empty(),
        "Describe the runner conditions"
    );
    let root = source::cache_root()?;
    fs::create_dir_all(root.join("runs"))?;
    let _guard = cache::lock(&root)?;
    let paired = args.formal || args.diagnostic;
    let pins = source::pin(paired)?;
    let environment = build::environment()?;
    let builds = root.join("builds").join(digest(&environment)?);
    fs::create_dir_all(&builds)?;
    let mut entries = Vec::new();
    let workloads = if args.formal {
        &pair::REQUIRED[..]
    } else {
        eprintln!("Single workload only. Ineligible for formal query acceptance.");
        std::slice::from_ref(&args.workload)
    };
    for &workload in workloads {
        let options = Args {
            workload,
            ..args.clone()
        };
        if let Some(entry) = run_series(
            &options,
            &root,
            &builds,
            &pins,
            &environment,
            entries.first(),
        )? {
            entries.push(entry);
        }
    }
    if args.formal {
        pair::publish(&root.join("runs"), entries)?;
    }
    Ok(())
}

fn run_series(
    args: &Args,
    root: &Path,
    builds: &Path,
    pins: &Pins,
    environment: &Value,
    first: Option<&cache::Entry>,
) -> Result<Option<cache::Entry>> {
    let dir = tempfile::Builder::new()
        .prefix("run-")
        .tempdir_in(root.join("runs"))?
        .keep();
    eprintln!("Retaining local baseline evidence in {}", dir.display());
    let result = (|| -> Result<Option<cache::Entry>> {
        write_json(&dir.join("pins.json"), &json!(pins))?;
        let session = args
            .formal
            .then(|| pair::session(first, &dir))
            .transpose()?;
        let mut report = collect(args, &dir, builds, pins.clone(), environment, session)?;
        report.observed_refs = source::observe(&report.pins);
        if report.observed_refs["changed"] != false {
            eprintln!(
                "Check reference freshness against the original pins: {}",
                report.observed_refs
            );
        }
        let entry = cache::finish(root, &dir, builds, &mut report)?;
        for (role, comparison) in &report.comparisons {
            if report.formal || report.diagnostic {
                let resource_status = if metrics::resources_within_limits(comparison) {
                    "paired CPU and RSS means within limits"
                } else {
                    "over limit or incomparable CPU/RSS, promotion disabled"
                };
                eprintln!("{role:?}: {} fresh blocks, {resource_status}", BLOCKS.len());
            } else {
                eprintln!(
                    "{role:?} screening cache: {}",
                    comparison["cache"]["status"]
                );
            }
        }
        eprintln!("Collection only. Review per-case deltas and all required gates separately.");
        println!("{}", dir.join("report.json").display());
        Ok(entry)
    })();
    if let Err(error) = &result {
        write_json(
            &dir.join("failure.json"),
            &json!({"complete":false, "error":format!("{error:#}")}),
        )?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_local_protocols_match_the_pinned_gate() -> Result<()> {
        use super::super::{run as run_query, LocalQueryArgs, Order};
        // A missing manifest stops execution just after protocol declaration.
        let tmp = tempfile::tempdir()?;
        let args = LocalQueryArgs {
            base: tmp.path().join("unused"),
            candidate: None,
            manifest: tmp.path().join("missing.tsv"),
            output: tmp.path().join("output"),
            mode: Mode::Measure,
            order: Order::Ab,
            workload: Workload::Regression,
        };
        assert!(!run_query(&args)?);
        let declared = read(&args.output.join("protocol.json"))?;
        let protocol = &declared["protocol"];
        assert_eq!(protocol["isolatedPerCase"], 40);
        assert_eq!(protocol.get("isolatedThresholdMs"), Some(&json!(100)));
        assert_eq!(
            digest(protocol)?,
            "12cdb022aea5120efc2edf7210a7fc7e0470393f4eb731d529ab8f4bc2760900"
        );
        let stock = LocalQueryArgs {
            workload: Workload::Complex,
            output: tmp.path().join("complex"),
            ..args
        };
        assert!(!run_query(&stock)?);
        let declared = read(&stock.output.join("protocol.json"))?;
        let protocol = &declared["protocol"];
        assert_eq!(protocol["cases"], 6);
        assert_eq!(protocol["pressurePerCase"], 100);
        assert_eq!(protocol["isolatedPerCase"], 0);
        assert_eq!(
            digest(protocol)?,
            "0c2e63ddd989214d7fc59f89a6b5d6f3352935a1697c10c2104c5252b60b3c2f"
        );
        Ok(())
    }

    #[test]
    fn daily_runs_only_head_and_every_formal_block_has_fresh_controls() {
        assert_eq!(schedule(false), [(0, Head)]);
        let blocks = schedule(true);
        assert_eq!(blocks.len(), 18);
        let mut permutations = std::collections::BTreeSet::new();
        for (i, block) in blocks.as_chunks::<3>().0.iter().enumerate() {
            let mut roles = block
                .iter()
                .map(|&(index, role)| {
                    assert_eq!(index, i);
                    role
                })
                .collect::<Vec<_>>();
            assert!(permutations.insert(roles.clone()));
            roles.sort();
            assert_eq!(roles, [Main, Stable, Head]);
        }
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }
    #[test]
    fn formal_cannot_be_narrowed_to_one_workload() {
        use clap::Parser;
        let parse = |extra: &[&str]| {
            Cli::try_parse_from(
                [
                    "local-baseline",
                    "--manifest",
                    "graphs.tsv",
                    "--conditions",
                    "quiet",
                ]
                .into_iter()
                .chain(extra.iter().copied()),
            )
        };
        for name in [
            "regression",
            "complex",
            "mixed",
            "complex-wide-distinct",
            "complex-dense-distinct",
        ] {
            assert!(
                parse(&["--formal", "--workload", name]).is_err(),
                "{name} bypassed the pair"
            );
            assert!(parse(&["--workload", name]).is_ok());
            let diag = parse(&["--workload", name, "--diagnostic"]).unwrap().args;
            assert!(diag.diagnostic && !diag.formal);
            assert_eq!(json!(diag.workload), name);
        }
        assert!(parse(&["--formal"]).unwrap().args.formal);
        assert!(parse(&["--formal", "--diagnostic"]).is_err());
        assert!(parse(&["--diagnostic"]).is_err());
    }
}
