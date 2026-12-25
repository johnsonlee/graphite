//! Resolve GitHub source identities without moving the developer's checkout or refs.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Pins {
    pub head: String,
    // Missing on older immutable reports. Never infer ancestry from candidate == head.
    #[serde(rename = "mergeBase", default)]
    pub merge_base: Option<String>,
    pub candidate: String,
    pub main: String,
    pub stable: String,
    pub tag: String,
    pub tree: String,
}

pub(super) fn output(command: &mut Command) -> Result<String> {
    let result = command.output().with_context(|| format!("{command:?}"))?;
    ensure!(
        result.status.success(),
        "{command:?} failed: {}{}",
        String::from_utf8_lossy(&result.stderr),
        String::from_utf8_lossy(&result.stdout)
    );
    Ok(String::from_utf8(result.stdout)?.trim_end().to_owned())
}

fn git(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(root).env("GIT_NO_REPLACE_OBJECTS", "1");
    cmd
}

pub(super) fn cache_root() -> Result<PathBuf> {
    let common = output(git(Path::new(".")).args([
        "rev-parse",
        "--path-format=absolute",
        "--git-common-dir",
    ]))?;
    Ok(PathBuf::from(common).join("graphite-local-baselines-v1"))
}

fn github(query: &str) -> Result<Vec<Value>> {
    let pages = output(Command::new("gh").args([
        "api",
        "--hostname",
        "github.com",
        "--paginate",
        "graphql",
        "-f",
        &format!("query={query}"),
    ]))?;
    serde_json::Deserializer::from_str(&pages)
        .into_iter::<Value>()
        .map(|page| {
            let page = page?;
            ensure!(
                page.get("errors").is_none(),
                "GitHub query failed: {}",
                page["errors"]
            );
            Ok(page)
        })
        .collect()
}

fn valid_sha(sha: &str) -> Result<()> {
    ensure!(
        sha.len() == 40 && sha.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid Git object ID"
    );
    Ok(())
}

fn oid(value: &Value) -> Result<&str> {
    let sha = value["oid"].as_str().context("missing Git object ID")?;
    valid_sha(sha)?;
    Ok(sha)
}

pub(super) fn tree(commit: &str) -> Result<String> {
    valid_sha(commit)?;
    output(git(Path::new(".")).args(["rev-parse", "--verify", &format!("{commit}^{{tree}}")]))
}

// A manually designated GitHub "latest" can be older than another published
// stable release. Compare publication dates across pages and peel the winning
// tag on GitHub so a stale local tag cannot silently supply the product.
fn upstream(pages: &[Value]) -> Result<(String, String, String)> {
    let mut main = None;
    let mut stable = None;
    for page in pages {
        let repo = &page["data"]["repository"];
        let tip = oid(&repo["ref"]["target"])?;
        if let Some(previous) = main {
            ensure!(previous == tip, "main moved during release discovery");
        }
        main = Some(tip);
        for release in repo["releases"]["nodes"]
            .as_array()
            .context("missing releases")?
        {
            if release["isDraft"] == false && release["isPrerelease"] == false {
                let date = release["publishedAt"]
                    .as_str()
                    .context("missing release date")?;
                if stable.is_none_or(|(last, _)| date > last) {
                    stable = Some((date, release));
                }
            }
        }
    }
    let (_, release) = stable.context("no published stable release")?;
    let tag = release["tagName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing stable tag")?;
    Ok((
        main.context("missing main")?.into(),
        oid(&release["tagCommit"])?.into(),
        tag.into(),
    ))
}

fn refs() -> Result<(String, String, String)> {
    upstream(&github(
        r#"query($endCursor: String) {
      repository(owner:"johnsonlee", name:"graphite") {
        ref(qualifiedName:"refs/heads/main") { target { oid } }
        releases(first:100, after:$endCursor) {
          pageInfo { hasNextPage endCursor }
          nodes { isDraft isPrerelease publishedAt tagName tagCommit { oid } }
        }
      }
    }"#,
    )?)
}

fn fetch_missing(root: &Path, sha: &str) -> Result<()> {
    let commit = format!("{sha}^{{commit}}");
    if !git(root)
        .args(["cat-file", "-e", &commit])
        .output()?
        .status
        .success()
    {
        output(git(root).args([
            "fetch",
            "--no-write-fetch-head",
            "--no-tags",
            "--no-recurse-submodules",
            "https://github.com/johnsonlee/graphite.git",
            sha,
        ]))?;
        output(git(root).args(["cat-file", "-e", &commit]))?;
    }
    Ok(())
}

fn candidate(
    root: &Path,
    main: &str,
    head: &str,
    formal: bool,
) -> Result<(String, String, String)> {
    let base = output(git(root).args(["merge-base", main, head]))?;
    if !formal || base == main {
        let tree = output(git(root).args(["rev-parse", &format!("{head}^{{tree}}")]))?;
        return Ok((head.to_owned(), tree, base));
    }
    // An unreferenced temporary merge, reproducible for these two source commits.
    // merge-tree fails on conflicts and leaves HEAD, index and worktree alone.
    let tree = output(git(root).args(["merge-tree", "--write-tree", main, head]))?;
    let mut commit = git(root);
    for who in ["AUTHOR", "COMMITTER"] {
        commit
            .env(format!("GIT_{who}_NAME"), "Graphite benchmark")
            .env(format!("GIT_{who}_EMAIL"), "benchmark@example.invalid")
            .env(format!("GIT_{who}_DATE"), "2000-01-01T00:00:00Z");
    }
    let sha = output(commit.args([
        "-c",
        "commit.gpgSign=false",
        "commit-tree",
        &tree,
        "-p",
        main,
        "-p",
        head,
        "-m",
        "Temporary Graphite benchmark integration",
    ]))?;
    Ok((sha, tree, base))
}

pub(super) fn pin(formal: bool) -> Result<Pins> {
    let root = Path::new(".");
    let head = output(git(root).args(["rev-parse", "--verify", "HEAD^{commit}"]))?;
    let (main, stable, tag) = refs()?;
    fetch_missing(root, &main)?;
    fetch_missing(root, &stable)?;
    let (candidate, tree, merge_base) = candidate(root, &main, &head, formal)?;
    Ok(Pins {
        head,
        merge_base: Some(merge_base),
        candidate,
        main,
        stable,
        tag,
        tree,
    })
}

fn changes(p: &Pins, head: &str, main: &str, stable: &str, tag: &str) -> Value {
    serde_json::json!({
        "changed":head!=p.head || main!=p.main || stable!=p.stable || tag!=p.tag,
        "head":head, "main":main, "stable":stable, "tag":tag
    })
}

// The inputs came from pinned Git objects. Moving names affect freshness,
// never the completeness of measurements made on those objects.
pub(super) fn observe(p: &Pins) -> Value {
    let current = || -> Result<Value> {
        let (main, stable, tag) = refs()?;
        let head = output(git(Path::new(".")).args(["rev-parse", "--verify", "HEAD^{commit}"]))?;
        Ok(changes(p, &head, &main, &stable, &tag))
    };
    current().unwrap_or_else(
        |error| serde_json::json!({"changed":null,"unavailable":format!("{error:#}")}),
    )
}

pub(super) fn main_still_at(tip: &str) -> Result<bool> {
    Ok(output(Command::new("gh").args([
        "api",
        "--hostname",
        "github.com",
        "repos/johnsonlee/graphite/git/ref/heads/main",
        "--jq",
        ".object.sha",
    ]))? == tip)
}

fn gate_passed(pr: &Value, head: &str) -> bool {
    let commit = &pr["commits"]["nodes"][0]["commit"];
    let contexts = &commit["statusCheckRollup"]["contexts"];
    let Some(checks) = contexts["nodes"].as_array() else {
        return false;
    };
    if commit["oid"] != head || contexts["totalCount"] != checks.len() {
        return false;
    }
    let mut gates = checks
        .iter()
        .filter(|check| check["name"] == "benchmark-regression-gate");
    let Some(gate) = gates.next() else {
        return false;
    };
    let suite = &gate["checkSuite"];
    gates.next().is_none()
        && gate["status"] == "COMPLETED"
        && gate["conclusion"] == "SUCCESS"
        && suite["app"]["slug"] == "github-actions"
        && suite["workflowRun"]["event"] == "pull_request"
        && suite["workflowRun"]["workflow"]["name"] == "Benchmark correctness and OOM"
}

fn proof(old: &Pins, tip: &str, commit: &Value) -> Result<Option<u64>> {
    ensure!(oid(commit)? == tip, "main moved before promotion");
    let parents = commit["parents"]["nodes"]
        .as_array()
        .context("missing main parents")?;
    if oid(&commit["tree"])? != old.tree
        || !(1..=2).contains(&parents.len())
        || oid(&parents[0])? != old.main
        || (parents.len() == 2 && oid(&parents[1])? != old.head)
    {
        return Ok(None);
    }
    for pr in commit["associatedPullRequests"]["nodes"]
        .as_array()
        .context("missing associated PRs")?
    {
        if pr["merged"] == true
            && pr["repository"]["nameWithOwner"] == "johnsonlee/graphite"
            && pr["baseRefName"] == "main"
            && pr["baseRefOid"] == old.main
            && pr["headRefOid"] == old.head
            && pr["mergeCommit"]["oid"] == tip
            && gate_passed(pr, &old.head)
        {
            return Ok(pr["number"].as_u64());
        }
    }
    Ok(None)
}

pub(super) fn merged(old: &Pins, tip: &str) -> Result<Option<u64>> {
    let pages = github(
        r#"query($endCursor: String) {
      repository(owner:"johnsonlee", name:"graphite") {
        ref(qualifiedName:"refs/heads/main") {
          target { oid ... on Commit {
            tree { oid }
            parents(first:3) { nodes { oid } }
            associatedPullRequests(first:10, after:$endCursor) {
              pageInfo { hasNextPage endCursor }
              nodes {
                number merged baseRefName baseRefOid headRefOid
                repository { nameWithOwner } mergeCommit { oid }
                commits(last:1) {
                  nodes { commit { oid statusCheckRollup {
                    contexts(first:100) {
                      totalCount
                      nodes { ... on CheckRun {
                        name status conclusion
                        checkSuite { app { slug } workflowRun { event workflow { name } } }
                      } }
                    }
                  } } }
                }
              }
            }
          } }
        }
      }
    }"#,
    )?;
    for page in &pages {
        if let Some(pr) = proof(old, tip, &page["data"]["repository"]["ref"]["target"])? {
            return Ok(Some(pr));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn latest_published_stable_uses_peeled_commit_across_pages() {
        let main = "1".repeat(40);
        let stable = "2".repeat(40);
        let release = |tag: &str, date: &str, draft: bool, pre: bool| {
            json!({
                "tagName":tag, "tagCommit":{"oid":stable}, "publishedAt":date,
                "isDraft":draft, "isPrerelease":pre
            })
        };
        let page = |nodes: Vec<Value>| {
            json!({"data":{"repository":{
                "ref":{"target":{"oid":main}}, "releases":{"nodes":nodes}
            }}})
        };
        let skipped = page(vec![
            release("rc", "2026-12-01", false, true),
            release("next", "2026-12-12", true, false),
        ]);
        assert!(upstream(std::slice::from_ref(&skipped)).is_err());
        let mut pages = [
            skipped,
            page(vec![release("older", "2026-10-01", false, false)]),
            page(vec![release("v2.19.0", "2026-11-16", false, false)]),
        ];
        assert_eq!(upstream(&pages).unwrap(), (main, stable, "v2.19.0".into()));
        pages[2]["data"]["repository"]["releases"]["nodes"][0]["tagCommit"] = Value::Null;
        assert!(upstream(&pages).is_err());
    }

    #[test]
    fn end_of_series_observation_labels_drift_without_repinning() {
        let pins = Pins {
            head: "head".into(),
            candidate: "head".into(),
            main: "main".into(),
            merge_base: Some("main".into()),
            stable: "stable".into(),
            tag: "v2".into(),
            tree: "tree".into(),
        };
        assert_eq!(
            changes(&pins, "head", "main", "stable", "v2")["changed"],
            false
        );
        for (h, m, s, t) in [
            ("new", "main", "stable", "v2"),
            ("head", "new", "stable", "v2"),
            ("head", "main", "new", "v3"),
        ] {
            assert_eq!(
                changes(&pins, h, m, s, t),
                json!({"changed":true,"head":h,"main":m,"stable":s,"tag":t})
            );
        }
        assert_eq!(pins.candidate, "head");
        assert_eq!(pins.main, "main");
    }

    #[test]
    fn promotion_requires_matching_tree_parents_pr_and_exact_head_gate() {
        let old = Pins {
            merge_base: None,
            head: "1".repeat(40),
            candidate: "2".repeat(40),
            main: "3".repeat(40),
            tag: "v2".into(),
            stable: "4".repeat(40),
            tree: "5".repeat(40),
        };
        let tip = "6".repeat(40);
        let gate = json!({"name":"benchmark-regression-gate","status":"COMPLETED","conclusion":"SUCCESS",
            "checkSuite":{"app":{"slug":"github-actions"},"workflowRun":{"event":"pull_request",
                "workflow":{"name":"Benchmark correctness and OOM"}}}});
        let mut commit = json!({"oid":tip,"tree":{"oid":old.tree},"parents":{"nodes":[{"oid":old.main}]},
        "associatedPullRequests":{"nodes":[{"number":300,"merged":true,"repository":{"nameWithOwner":"johnsonlee/graphite"},
          "baseRefName":"main","baseRefOid":old.main,"headRefOid":old.head,"mergeCommit":{"oid":tip},
          "commits":{"nodes":[{"commit":{"oid":old.head,"statusCheckRollup":{"contexts":{"totalCount":1,"nodes":[gate]}}}}]}
        }]}});
        assert_eq!(proof(&old, &tip, &commit).unwrap(), Some(300));
        assert!(proof(&old, &old.main, &commit).is_err());
        commit["parents"]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"oid":old.head}));
        assert_eq!(proof(&old, &tip, &commit).unwrap(), Some(300));
        for path in ["/tree/oid", "/parents/nodes/0/oid", "/parents/nodes/1/oid"] {
            let mut other = commit.clone();
            *other.pointer_mut(path).unwrap() = json!(old.candidate);
            assert_eq!(proof(&old, &tip, &other).unwrap(), None, "{path}");
        }
        for path in [
            "/merged",
            "/repository/nameWithOwner",
            "/baseRefName",
            "/baseRefOid",
            "/headRefOid",
            "/mergeCommit/oid",
            "/commits/nodes/0/commit/oid",
            "/commits/nodes/0/commit/statusCheckRollup/contexts/totalCount",
            "/commits/nodes/0/commit/statusCheckRollup/contexts/nodes/0/conclusion",
            "/commits/nodes/0/commit/statusCheckRollup/contexts/nodes/0/checkSuite/app/slug",
        ] {
            let mut other = commit.clone();
            *other["associatedPullRequests"]["nodes"][0]
                .pointer_mut(path)
                .unwrap() = Value::Null;
            assert_eq!(proof(&old, &tip, &other).unwrap(), None, "{path}");
        }
    }

    #[test]
    fn divergent_branch_is_integrated_reproducibly_without_touching_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| output(git(root).args(args)).unwrap();
        run(&["init", "-b", "main"]);
        run(&["config", "user.name", "Graphite test"]);
        run(&["config", "user.email", "test@example.invalid"]);
        run(&["config", "commit.gpgSign", "false"]);
        let commit = |path: &str, text: &str| {
            fs::write(root.join(path), text).unwrap();
            run(&["add", path]);
            run(&["commit", "-m", text]);
            run(&["rev-parse", "HEAD"])
        };
        let base = commit("shared", "base");
        let main = commit("shared", "updated");
        run(&["checkout", "-b", "feature", &base]);
        let head = commit("feature", "added");
        assert_eq!(candidate(root, &base, &head, true).unwrap().0, head);
        fs::write(root.join("shared"), "uncommitted").unwrap();
        let daily = candidate(root, &main, &head, false).unwrap();
        assert_eq!(daily.0, head);
        assert_eq!(daily.2, base);
        let merged = candidate(root, &main, &head, true).unwrap();
        assert_eq!(merged.2, base);
        assert_ne!(merged.0, head);
        assert_eq!(merged, candidate(root, &main, &head, true).unwrap());
        assert_eq!(run(&["show", &format!("{}:shared", merged.0)]), "updated");
        assert_eq!(run(&["show", &format!("{}:feature", merged.0)]), "added");
        assert_eq!(run(&["rev-parse", "HEAD"]), head);
        assert_eq!(
            fs::read_to_string(root.join("shared")).unwrap(),
            "uncommitted"
        );
        let conflicting = commit("shared", "incompatible");
        assert!(candidate(root, &main, &conflicting, true).is_err());
    }
}
