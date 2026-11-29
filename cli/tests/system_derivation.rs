//! Drive derivation and typed selection through the installed CLI's normal entry points.
#[path = "../../backend/storage/tests/support/system_view.rs"]
mod fixture;
use graphite_schema::system::derivation;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn run(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
    Command::new(env!("CARGO_BIN_EXE_graphite"))
        .args(args)
        .output()
        .unwrap()
}
fn derive(root: &Path, view: &str, output: &Path, with_sdk: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_graphite"));
    cmd.args(["facts", "derive-system"])
        .arg(root.join("views"))
        .args(["--view", view, "--dependency"])
        .arg(root.join("deployments"));
    if with_sdk {
        cmd.arg("--dependency").arg(root.join("sdk"));
    }
    cmd.arg("-o").arg(output).output().unwrap()
}
fn ok(result: Output) -> Vec<u8> {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for path in std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
        {
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(base).unwrap().to_owned(),
                    std::fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    files
}
#[test]
fn saved_rule_results_are_queryable_with_their_sources_in_directory_and_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (views, deployments, sdk) = fixture::write_view_fixture(root);
    let expected_dependencies = [views, deployments, sdk].map(|s| json!(s.snapshot()));
    std::fs::write(root.join("views/source-only.txt"), b"source auxiliary file").unwrap();
    let inputs = ["views", "deployments", "sdk"].map(|name| (name, snapshot(&root.join(name))));
    for (view, name, expected_status) in [
        ("staging", "out", "bound"),
        ("production", "out.graphite", "candidates"),
    ] {
        let output = root.join(name);
        let bytes = ok(derive(root, view, &output, true));
        let evaluation: Value = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{view} returned invalid JSON: {error}: {}",
                String::from_utf8_lossy(&bytes)
            )
        });
        assert_eq!(
            evaluation["definition"],
            json!(derivation::definition_id("Evaluation"))
        );
        let saved = graphite_storage::GraphSource::capture(&output).unwrap();
        assert!(saved.bytes("source-only.txt").unwrap().is_none());
        assert_eq!(
            graphite_storage::Graph::load_source(saved)
                .unwrap()
                .node_count(),
            0
        );
        let inventory: Value = serde_json::from_slice(&ok(run([
            OsStr::new("facts"),
            OsStr::new("inventory"),
            output.as_os_str(),
        ])))
        .unwrap();
        assert_eq!(evaluation["scope"], inventory["inventory"]["scope"]);
        let deps = inventory["inventory"]["dependencies"].as_array().unwrap();
        assert_eq!(deps.len(), 3);
        for source in &expected_dependencies {
            assert!(
                deps.contains(source),
                "missing exact source snapshot {source}"
            );
        }
        let select = |sources: &[&str]| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_graphite"));
            cmd.args(["facts", "select"]).arg(&output).args([
                "--namespace",
                derivation::NAMESPACE,
                "--name",
                "Resolution",
                "--version",
                "1",
            ]);
            for source in sources {
                cmd.arg("--dependency").arg(root.join(source));
            }
            cmd.output().unwrap()
        };
        assert!(!select(&["views", "deployments"]).status.success());
        let stdout = String::from_utf8(ok(select(&["views", "deployments", "sdk"]))).unwrap();
        let mut lines: Vec<Value> = stdout
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let summary = lines.pop().unwrap();
        assert_eq!(summary["execution_complete"], true);
        assert_eq!(summary["records_emitted"], 3);
        let mut statuses = BTreeMap::new();
        for r in lines {
            let roles = &r["record"]["roles"];
            assert_eq!(roles["evaluation"]["value"], evaluation);
            let request = &roles["request"]["value"];
            assert_eq!(request["scope"], "deployments");
            assert_eq!(request["definition"]["name"], "Request");
            statuses.insert(
                request["id"].as_str().unwrap().to_owned(),
                roles["status"]["value"].as_str().unwrap().to_owned(),
            );
        }
        assert_eq!(
            statuses,
            BTreeMap::from([
                ("C7".into(), expected_status.into()),
                ("C8".into(), expected_status.into()),
                ("B2".into(), "unresolved".into())
            ])
        );
    }
    for (name, before) in inputs {
        assert_eq!(
            snapshot(&root.join(name)),
            before,
            "source {name} was modified"
        );
    }
}

#[test]
fn failed_derivation_does_not_publish_or_overwrite_an_existing_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fixture::write_view_fixture(root);
    let before = snapshot(&root.join("views"));
    let missing = root.join("missing-dependency.graphite");
    let error = derive(root, "staging", &missing, false);
    assert!(!error.status.success());
    assert!(!missing.exists());
    assert!(!root.join("missing-dependency.graphite.sha256").exists());
    for name in ["existing", "existing.graphite"] {
        let out = root.join(name);
        let sentinel = if name.ends_with(".graphite") {
            out.clone()
        } else {
            std::fs::create_dir(&out).unwrap();
            out.join("keep")
        };
        std::fs::write(&sentinel, b"untouched").unwrap();
        assert!(!derive(root, "staging", &out, true).status.success());
        assert_eq!(std::fs::read(sentinel).unwrap(), b"untouched");
    }
    assert_eq!(snapshot(&root.join("views")), before);
}
