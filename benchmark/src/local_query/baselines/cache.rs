//! One atomic index per matched workload. Every referenced run is immutable.
//! The lock spans collection because even disjoint workloads share a server port.
use super::*;
use std::fs::File;

pub(super) fn lock(root: &Path) -> Result<File> {
    let lock = File::options()
        .create(true)
        .append(true)
        .open(root.join("lock"))?;
    lock.try_lock()
        .context("Another local baseline run is active")?;
    Ok(lock)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Entry {
    pub(super) run: String,
    seal: String,
}

impl Entry {
    pub(super) fn record(dir: &Path) -> Result<Self> {
        let mut paths = Vec::new();
        super::super::files(dir, &mut paths)?;
        paths.sort();
        let hashes = paths
            .into_iter()
            .map(|path| Ok((path.strip_prefix(dir)?.to_path_buf(), file_sha(&path)?)))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            run: dir
                .file_name()
                .and_then(|name| name.to_str())
                .context("Missing run name")?
                .into(),
            seal: digest(&hashes)?,
        })
    }

    fn directory(&self, root: &Path) -> Result<PathBuf> {
        self.in_runs(&root.join("runs"))
    }
    pub(super) fn in_runs(&self, runs: &Path) -> Result<PathBuf> {
        ensure!(
            self.run.starts_with("run-")
                && self
                    .run
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "Invalid cache run name"
        );
        let dir = runs.join(&self.run);
        ensure!(!dir.is_symlink(), "Invalid evidence directory");
        Ok(dir)
    }
    fn load(&self, root: &Path, identity: &str) -> Result<Report> {
        let dir = self.directory(root)?;
        ensure!(
            Self::record(&dir)? == *self,
            "Missing or corrupted raw evidence"
        );
        let saved: Report = serde_json::from_slice(&fs::read(dir.join("report.json"))?)?;
        ensure!(
            (saved.formal ^ saved.diagnostic)
                && saved.identity == identity
                && [Head, Main, Stable].iter().all(|role| saved
                    .products
                    .get(role)
                    .is_some_and(|p| p.blocks.len() == BLOCKS.len())),
            "Unmatched or incomplete three-way series"
        );
        Ok(saved)
    }
}

// Main, stable and a promotion may refer to the same multi-GB series.
// Verify its raw files once per invocation, never once per comparison.
struct Evidence<'a> {
    root: &'a Path,
    identity: &'a str,
    verified: BTreeMap<Entry, Report>,
}

impl Evidence<'_> {
    fn get(&mut self, entry: &Entry) -> Result<&Report> {
        use std::collections::btree_map::Entry::*;
        Ok(match self.verified.entry(entry.clone()) {
            Occupied(saved) => saved.into_mut(),
            Vacant(slot) => slot.insert(entry.load(self.root, self.identity)?),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Reference {
    entry: Entry,
    revision: String,
    promotion: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Index {
    main: Option<Reference>,
    stable: Option<Reference>,
    pending: BTreeMap<String, Entry>,
}

impl Index {
    fn stage(&mut self, entry: Entry, report: &Report) {
        let reference = |sha: &str| {
            Some(Reference {
                entry: entry.clone(),
                revision: sha.into(),
                promotion: None,
            })
        };
        if self
            .main
            .as_ref()
            .is_none_or(|m| m.revision != report.pins.main)
        {
            self.pending.clear();
        }
        self.main = reference(&report.pins.main);
        self.stable = reference(&report.pins.stable);
        if report.diagnostic {
            return;
        }
        self.pending.remove(&report.pins.head);
        if eligible(report) {
            self.pending.insert(report.pins.head.clone(), entry);
        }
    }

    // Match the tested base and the exact pending run even when several PRs
    // were measured against that same main. Never advance stable here.
    fn promote(&mut self, previous: &Pins, entry: &Entry, tip: &str, pr: u64) -> Result<()> {
        ensure!(
            self.main
                .as_ref()
                .is_some_and(|r| r.revision == previous.main)
                && self.pending.get(&previous.head) == Some(entry),
            "Prior main baseline or pending candidate changed"
        );
        self.main = Some(Reference {
            entry: entry.clone(),
            revision: tip.into(),
            promotion: Some(pr),
        });
        self.pending.clear();
        Ok(())
    }
}

fn eligible(report: &Report) -> bool {
    report.formal
        && !report.diagnostic
        && [Main, Stable].iter().all(|role| {
            report
                .comparisons
                .get(role)
                .is_some_and(metrics::resources_within_limits)
        })
}

fn snapshot(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        result => Ok(Some(result?)),
    }
}

fn commit(
    path: &Path,
    before: Option<Vec<u8>>,
    index: &Index,
    check: impl FnOnce() -> bool,
) -> Result<bool> {
    let parent = path.parent().context("Missing index directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut temp, index)?;
    temp.as_file().sync_all()?;
    if !check() {
        return Ok(false);
    }
    ensure!(
        !crate::process::is_cancelled(),
        "Cancelled before publishing"
    );
    ensure!(snapshot(path)? == before, "Local baseline index changed");
    temp.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(true)
}

fn verify_product(builds: &Path, product: &Product, revision: &str) -> Result<()> {
    let tree = source::tree(revision)?;
    ensure!(
        product.tree == tree && file_sha(&build::cached(builds, &tree, false)?)? == product.sha256,
        "Build or binary no longer matches"
    );
    Ok(())
}

fn reconcile(
    evidence: &mut Evidence<'_>,
    builds: &Path,
    index: &mut Index,
    report: &Report,
) -> Result<bool> {
    if index
        .main
        .as_ref()
        .is_none_or(|r| r.revision == report.pins.main)
    {
        return Ok(false);
    }
    let tip = &report.pins.main;
    let tree = source::tree(tip)?;
    for entry in index.pending.values() {
        // Eliminate unrelated PRs before hashing their request archives. A
        // matching hint still requires full verification and GitHub proof.
        let Ok(hint) = entry
            .directory(evidence.root)
            .and_then(|dir| read(&dir.join("pins.json")))
        else {
            continue;
        };
        if hint["tree"] != tree {
            continue;
        }
        let saved = match evidence.get(entry) {
            Ok(saved) => saved,
            Err(e) => {
                eprintln!("Skipping invalid pending run {}: {e:#}", entry.run);
                continue;
            }
        };
        if saved.pins.tree != tree || !eligible(saved) {
            continue;
        }
        if let Some(pr) = source::merged(&saved.pins, tip)? {
            verify_product(builds, &saved.products[&Head], tip)?;
            index.promote(&saved.pins, &entry.clone(), tip, pr)?;
            eprintln!("Verified merged PR #{pr} at {tip} for screening");
            return Ok(true);
        }
    }
    Ok(false)
}

fn screen(
    evidence: &mut Evidence<'_>,
    builds: &Path,
    reference: Option<&Reference>,
    report: &Report,
    role: Role,
) -> Result<Value> {
    let reference = reference.context("No compatible three-way baseline")?;
    let revision = role.revision(&report.pins);
    ensure!(revision == reference.revision, "Baseline revision changed");
    let saved = evidence.get(&reference.entry)?;
    let measured = if reference.promotion.is_some() {
        ensure!(role == Main && eligible(saved), "Invalid promotion");
        Head
    } else {
        ensure!(
            role.revision(&saved.pins) == revision,
            "Incorrect baseline source"
        );
        role
    };
    if role == Stable {
        ensure!(saved.pins.tag == report.pins.tag, "Stable tag changed");
    }
    verify_product(builds, &saved.products[&measured], revision)?;
    screening_comparison(report, saved, measured, reference)
}

fn screening_comparison(
    report: &Report,
    saved: &Report,
    measured: Role,
    reference: &Reference,
) -> Result<Value> {
    let baseline = &saved.products[&measured];
    if saved.oracle_sha256 != report.oracle_sha256 {
        return Ok(
            json!({"cache":{"status":"oracle-mismatch","source":reference}, "paired":false}),
        );
    }
    let mut comparison = metrics::compare(&report.products[&Head].blocks, &baseline.blocks)?;
    comparison["cache"] =
        json!({"status":"hit","source":reference,"tested":saved.pins,"role":measured});
    Ok(comparison)
}

fn decode_index(before: Option<&[u8]>, dir: &Path) -> Result<Index> {
    let Some(bytes) = before else {
        return Ok(Index::default());
    };
    match serde_json::from_slice(bytes) {
        Ok(index) => Ok(index),
        Err(error) => {
            // A broken pointer cannot be consumed. Keep it for diagnosis and let
            // a completed formal run repair it under the same compare-and-swap.
            fs::write(dir.join("invalid-index.json"), bytes)?;
            eprintln!("Corrupt baseline index, ignoring all pointers: {error}");
            Ok(Index::default())
        }
    }
}

fn mark_ancestry(comparison: &mut Value, pins: &Pins) {
    let behind = pins.merge_base.as_ref().map(|base| base != &pins.main);
    comparison["behindMain"] = json!(behind);
    if behind == Some(true) {
        comparison["attribution"] =
            json!("HEAD lacks upstream commits. This delta includes changes since the merge base.");
    }
}

pub(super) fn finish(
    root: &Path,
    dir: &Path,
    builds: &Path,
    report: &mut Report,
) -> Result<Option<Entry>> {
    let path = root.join(format!("{}.json", report.identity));
    let before = snapshot(&path)?;
    let mut index = decode_index(before.as_deref(), dir)?;
    if report.formal || report.diagnostic {
        // Stage the versions actually measured. Later readers check the exact
        // revisions and cannot substitute these samples for moved references.
        write_json(&dir.join("report.json"), &json!(report))?;
        let entry = Entry::record(dir)?;
        index.stage(entry.clone(), report);
        commit(&path, before, &index, || true)?;
        return Ok(Some(entry));
    }

    let identity = report.identity.clone();
    let mut evidence = Evidence {
        root,
        identity: &identity,
        verified: BTreeMap::new(),
    };
    let promoted = reconcile(&mut evidence, builds, &mut index, report).unwrap_or_else(|error| {
        eprintln!("Cannot verify promotion, keeping previous references: {error:#}");
        false
    });
    if promoted
        && !commit(&path, before.clone(), &index, || {
            source::main_still_at(&report.pins.main).unwrap_or_else(|error| {
                eprintln!("Cannot verify main immediately before promotion: {error:#}");
                false
            })
        })?
    {
        index = decode_index(before.as_deref(), dir)?;
        report.observed_refs["promotionSkipped"] =
            json!("Current merge tip could not be confirmed");
    }
    for (role, reference) in [(Main, index.main.as_ref()), (Stable, index.stable.as_ref())] {
        let mut comparison =
            screen(&mut evidence, builds, reference, report, role).unwrap_or_else(|error| {
                eprintln!("{role:?} screening unavailable: {error:#}");
                json!({"cache":{"status":"miss","reason":format!("{error:#}")},"paired":false})
            });
        if role == Main {
            mark_ancestry(&mut comparison, &report.pins);
        }
        report.comparisons.insert(role, comparison);
    }
    write_json(&dir.join("report.json"), &json!(report))?;
    ensure!(
        report
            .comparisons
            .values()
            .all(|row| row["cache"]["status"] != "oracle-mismatch"),
        "Complete typed responses differ from cached baseline"
    );
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series() -> Report {
        let mut report = Report {
            observed_refs: Value::Null,
            pins: Pins {
                merge_base: Some("old".into()),
                head: "pr".into(),
                candidate: "integration".into(),
                tree: "tree".into(),
                main: "old".into(),
                stable: "release".into(),
                tag: "v1".into(),
            },
            formal: true,
            diagnostic: false,
            performance_acceptance: false,
            identity: "settings".into(),
            oracle_sha256: "typed".into(),
            products: BTreeMap::new(),
            comparisons: BTreeMap::new(),
        };
        let block: Metrics = serde_json::from_value(json!({
            "loading.ready.cpuSeconds":1, "loading.lifetime.cpuSeconds":1,
            "loading.lifetime.peakRssBytes":2, "first-use.cpuSeconds":1, "warmup.cpuSeconds":1,
            "pressure.cpuSeconds":1, "query.lifetime.cpuSeconds":4,"query.lifetime.peakRssBytes":5
        }))
        .unwrap();
        for role in [Main, Stable, Head] {
            report.products.insert(
                role,
                Product {
                    tree: "tree".into(),
                    sha256: "binary".into(),
                    blocks: vec![block.clone(); 6],
                },
            );
        }
        for r in [Main, Stable] {
            report.comparisons.insert(
                r,
                metrics::compare(&report.products[&Head].blocks, &report.products[&r].blocks)
                    .unwrap(),
            );
        }
        report
    }

    #[test]
    fn only_intact_matched_formal_evidence_can_be_read() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("runs/run-abc");
        fs::create_dir_all(&dir)?;
        let mut report = series();
        let file = dir.join("report.json");
        write_json(&file, &json!(report))?;
        fs::write(dir.join("body"), "all rows")?;
        let entry = Entry::record(&dir)?;
        let load = |e: &Entry| e.load(root.path(), "settings");
        assert_eq!(load(&entry)?.pins, report.pins);
        assert!(entry.load(root.path(), "new controller").is_err());
        fs::write(dir.join("body"), "lost row")?;
        assert!(load(&entry).is_err());
        report.formal = false;
        write_json(&file, &json!(report))?;
        assert!(load(&Entry::record(&dir)?).is_err());
        report.formal = true;
        report.products.get_mut(&Stable).unwrap().blocks.pop();
        write_json(&file, &json!(report))?;
        assert!(load(&Entry::record(&dir)?).is_err());
        assert!(load(&Entry {
            run: "run-../".into(),
            seal: entry.seal
        })
        .is_err());
        Ok(())
    }

    #[test]
    fn diagnostic_refreshes_both_references_without_promotion() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("runs/run-diagnostic");
        fs::create_dir_all(&dir)?;
        let mut report = series();
        report.formal = false;
        report.diagnostic = true;
        let entry = finish(root.path(), &dir, root.path(), &mut report)?.unwrap();
        let saved = entry.load(root.path(), "settings")?;
        assert!(saved.diagnostic && !saved.formal && !eligible(&saved));
        let mut index: Index =
            serde_json::from_slice(&fs::read(root.path().join("settings.json"))?)?;
        assert_eq!(index.main.as_ref().unwrap().revision, report.pins.main);
        assert_eq!(index.stable.as_ref().unwrap().revision, report.pins.stable);
        assert!(index.pending.is_empty());
        assert!(index.promote(&report.pins, &entry, "merged", 4).is_err());

        let mut legacy = json!(series());
        legacy.as_object_mut().unwrap().remove("diagnostic");
        write_json(&dir.join("report.json"), &legacy)?;
        let historical = Entry::record(&dir)?.load(root.path(), "settings")?;
        assert!(historical.formal && !historical.diagnostic);
        Ok(())
    }

    #[test]
    fn promotion_tracks_exact_pr_leaves_stable_and_rejects_resource_misses() -> Result<()> {
        let mut index = Index::default();
        let mut report = series();
        let entry = Entry {
            run: "run-a".into(),
            seal: "original".into(),
        };
        index.stage(entry.clone(), &report);
        let stable = index.stable.clone();
        let mut other = report.pins.clone();
        other.main = "different".into();
        assert!(index.promote(&other, &entry, "merge", 4).is_err());
        assert!(index
            .promote(
                &report.pins,
                &Entry {
                    run: "run-b".into(),
                    seal: "replacement".into()
                },
                "merge",
                4
            )
            .is_err());
        index.promote(&report.pins, &entry, "merge", 4)?;
        assert_eq!(
            index.main,
            Some(Reference {
                entry: entry.clone(),
                revision: "merge".into(),
                promotion: Some(4)
            })
        );
        assert_eq!(index.stable, stable);
        assert!(index.pending.is_empty());
        assert!(index.promote(&report.pins, &entry, "merge", 4).is_err());
        report.comparisons.get_mut(&Stable).unwrap()["metrics"]["pressure.cpuSeconds"]
            ["over5Percent"] = json!(true);
        index.stage(entry.clone(), &report);
        assert!(index.pending.is_empty());
        assert!(index.promote(&report.pins, &entry, "merge", 4).is_err());
        Ok(())
    }

    #[test]
    fn cached_comparison_uses_promoted_head_and_never_pairs_or_hides_changed_results() -> Result<()>
    {
        let mut saved = series();
        let mut daily = series();
        daily.formal = false;
        daily.products.retain(|k, _| *k == Head);
        daily.products.get_mut(&Head).unwrap().blocks.truncate(1);
        let measured: Metrics = serde_json::from_value(json!({
            "loading.ready.cpuSeconds":2,"loading.lifetime.cpuSeconds":2,
            "loading.lifetime.peakRssBytes":3,"first-use.cpuSeconds":2,"warmup.cpuSeconds":1,
            "pressure.cpuSeconds":1,"query.lifetime.cpuSeconds":4,"query.lifetime.peakRssBytes":5
        }))?;
        saved.products.get_mut(&Head).unwrap().blocks = vec![measured; 6];
        let reference = Reference {
            entry: Entry {
                run: "run-pr".into(),
                seal: "seal".into(),
            },
            revision: "merge".into(),
            promotion: Some(4),
        };
        let comparison = screening_comparison(&daily, &saved, Head, &reference)?;
        assert_eq!(comparison["cache"]["source"]["promotion"], 4);
        assert_eq!(comparison["cache"]["tested"]["candidate"], "integration");
        assert_eq!(comparison["cache"]["role"], "head");
        assert_eq!(comparison["paired"], false);
        assert_eq!(
            comparison["metrics"]["loading.ready.cpuSeconds"]["delta"],
            -1.0
        );
        daily.oracle_sha256 = "different".into();
        let bad = screening_comparison(&daily, &saved, Head, &reference)?;
        assert_eq!(bad["cache"]["status"], "oracle-mismatch");
        assert!(bad.get("metrics").is_none());
        Ok(())
    }

    #[test]
    fn corrupt_index_is_preserved_and_recoverable_only_from_fresh_results() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("index");
        fs::write(&path, b"{")?;
        let before = snapshot(&path)?;
        let mut index = decode_index(before.as_deref(), root.path())?;
        assert_eq!(index, Index::default());
        assert_eq!(snapshot(&path)?, before);
        assert_eq!(fs::read(root.path().join("invalid-index.json"))?, b"{");
        index.stage(
            Entry {
                run: "run-new".into(),
                seal: "fresh".into(),
            },
            &series(),
        );
        commit(&path, before, &index, || true)?;
        assert_eq!(
            decode_index(snapshot(&path)?.as_deref(), root.path())?,
            index
        );
        Ok(())
    }

    #[test]
    fn stale_formal_measurements_remain_pinned_and_behind_screenings_warn() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("runs/run-stale");
        fs::create_dir_all(&dir)?;
        let mut measured = series();
        measured.observed_refs =
            json!({"changed":true,"head":"later","main":"new","stable":"next","tag":"v2"});
        finish(temp.path(), &dir, temp.path(), &mut measured)?;
        let saved = read(&dir.join("report.json"))?;
        assert_eq!(saved["observedRefs"]["main"], "new");
        assert_eq!(saved["pins"]["main"], "old");
        assert!(!dir.join("failure.json").exists());
        let mut daily = series();
        daily.formal = false;
        daily.pins.merge_base = Some("ancestor".into());
        daily.pins.main = "new".into();
        daily.pins.stable = "next".into();
        daily.observed_refs = json!({"changed":true,"head":"later"});
        let screen = temp.path().join("runs/run-daily");
        fs::create_dir(&screen)?;
        finish(temp.path(), &screen, temp.path(), &mut daily)?;
        let saved = read(&screen.join("report.json"))?;
        assert_eq!(
            saved["comparisons"]["main"]["cache"]["reason"],
            "Baseline revision changed"
        );
        assert_eq!(saved["comparisons"]["main"]["behindMain"], true);
        assert!(saved["comparisons"]["main"]["attribution"]
            .as_str()
            .unwrap()
            .contains("merge base"));
        assert!(saved["comparisons"]["stable"].get("behindMain").is_none());
        Ok(())
    }

    #[test]
    fn concurrent_writer_or_moved_tip_cannot_publish() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("index");
        let guard = lock(root.path())?;
        assert!(lock(root.path()).is_err());
        let index = Index::default();
        commit(&path, None, &index, || true)?;
        let previous = snapshot(&path)?;
        assert!(!commit(&path, previous.clone(), &index, || false)?);
        assert_eq!(snapshot(&path)?, previous);
        fs::write(&path, b"newer")?;
        assert!(commit(&path, previous, &index, || true).is_err());
        assert_eq!(fs::read(&path)?, b"newer");
        drop(guard);
        lock(root.path())?;
        Ok(())
    }
}
