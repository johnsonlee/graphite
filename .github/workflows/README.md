# GitHub Actions workflows

English · [简体中文](README.zh.md)

Workflows wire together checks, artifacts and publishing. Benchmark execution lives in
[`benchmark/`](../../benchmark/README.md). CI helpers and the local evidence checker
live in [`.github/scripts/`](../scripts/README.md).

## Workflow index

| Workflow | Trigger | Responsibility |
| --- | --- | --- |
| [`build.yml`](build.yml) — Run unit tests | Branch pushes matching `*`, PRs targeting `**`, `repository_dispatch: test` | Check TypeScript helpers, test Explorer web state, run Gradle checks, enforce 100% application line coverage on PRs, and update coverage/CI status comments. |
| [`rust.yml`](rust.yml) — Rust | Branch pushes matching `*`, PRs targeting `**` | Format, lint, build and test Rust; check static Linux binaries and container startup; exercise real JVM construction, persisted graphs and Kotlin/Rust response parity. Also compile-check the workspace on Windows. |
| [`benchmark.yml`](benchmark.yml) — Benchmark correctness and OOM | PRs targeting `**` | Check hosted correctness, completion and OOM. For product changes require local real64 results against main and the latest stable release. |
| [`benchmark-comment.yml`](benchmark-comment.yml) — Update benchmark report comment | Completion of Benchmark correctness and OOM; only PR-originated runs are published | Validate report provenance and update one benchmark comment for the current PR head. |
| [`benchmark-pages.yml`](benchmark-pages.yml) — Benchmark Pages | PRs and `main` pushes touching report inputs or the workflow, or manual dispatch on `main` | Test and render both languages. Only `main` can publish the generated site. |
| [`publish.yml`](publish.yml) — Publish | `v*` tag pushes, `repository_dispatch: publish`, or manual dispatch | Build release assets and publish them, or rehearse the release with manual dry-run mode. Jobs are restricted to the `johnsonlee` repository owner. |

The literal branch patterns above reflect the YAML: `*` does not match a slash in a
branch name. PR workflows use `**`. Rust has no path filter because JVM/frontend and
fixture changes can affect its integration checks too.

## PR checks and benchmark reporting

The correctness workflows run independently. Their job names are:

| Workflow | Check names |
| --- | --- |
| JVM and CI scripts | `run-unit-test` |
| Rust | `rust-build-test`, `rust-check-windows` |
| Benchmark | `benchmark-harness-tests`, `benchmark-base-head` and `benchmark-local-evidence` must all pass for `benchmark-regression-gate` |

`rust-check-windows` runs `cargo check`; it is not a Windows execution test suite.
Keep `benchmark-regression-gate` required in the repository's branch protection
or ruleset. The workflow determines its result for every PR, including documentation changes.

`build.yml` keeps one marked CI status comment per PR. The first failure creates it;
subsequent failures replace its log excerpt and run link. A later successful run
updates the same comment to show recovery; a PR with no previous failure gets no new
status comment. Existing GitHub Actions failure comments are reused during migration.
The publisher checks the current PR head and run/attempt ordering, and ignores human
comments. Superseded PR runs are cancelled to limit concurrent writes; push runs are not cancelled.

The benchmark workflow has four jobs.

1. **Harness** resolves the comparison merge-base, builds and tests the controller
   from the trusted target branch tip, then uploads that binary for the comparison job.
2. **Comparison** checks out base, head and the same trusted harness, then invokes one
   `graphite-benchmark run` command. Rust owns preparation, JMH build/save, production
   Rust server load/query, source identities and artifact paths. An independent
   `always()` report step re-renders available evidence even if the controller is killed.
3. **Local evidence** checks the full diff using the target branch classifier. The first
   migration in #301 pins the classifier by SHA-256. For product changes the job checks
   the [formal three-revision submission](../../benchmark/README.md#submit-local-evidence)
   from the PR source repository's `benchmark-evidence/<full-head-SHA>` branch.
   It verifies revisions and recomputes the metrics against each baseline separately.
4. **Gate** requires all three jobs to succeed. Missing or stale evidence, incomplete
   execution, correctness failures, OOM and local regressions block the check.

Build/save validation uses the JVM frontend's JMH harness. Load/query uses production
Rust servers and the real64 multi-graph workload. JAR benchmarks use a fixed 4 GiB
maximum JVM heap. The APK policy is 8 GiB, but APK fixture integration is deferred;
the current four fixtures are JARs. The separate production CLI-default check in
`rust.yml` tests its 8 GiB default and a 2 GiB user override through Java MXBeans.

Hosted timings remain informational. Reports compare base/head
values and retain unavailable or failed measurements explicitly. See the
[benchmark protocol](../../benchmark/README.md) for sampling, workload and heap details.

## Why the benchmark comment has its own workflow

`benchmark.yml` executes candidate code with `contents: read`. The follow-up
`workflow_run` publisher uses trusted workflow code and has `actions: read` plus
`pull-requests: write`. It downloads the report as data; it does not execute a PR checkout
with its write token. Keeping this publishing step separate also supports fork PRs.

The publisher checks the run/attempt, comparison merge-base and current PR head/base
before updating the marked bot comment. New commits update that comment rather than
create another one; stale runs cannot replace newer results. Missing artifacts produce
an explicit failure/unavailable result. Publication is serialized without cancelling
an in-flight publisher, while benchmark runs cancel superseded runs for the same PR.

The publisher must first exist on the default branch to receive completion events.
During the initial controller migration, PR #179 has a narrowly scoped fixed-snapshot
bootstrap because its base predates the Rust controller. The exact exception is in
`benchmark.yml`; normal PRs use their trusted target base's controller.

## Publishing benchmark data

Update the public data in [`benchmark/pages/data/`](../../benchmark/pages/data/) through
a PR. Changes anywhere under `benchmark/pages/` or to `benchmark-pages.yml` trigger the
same tests and static build. PRs run with read-only access and skip the Pages upload
and deployment. The report uses existing measurements. Pages-only changes run
the hosted checks without repeating product measurements.

After merge, the `main` workflow uploads only the generated `_site/` directory. A
separate job deploys to the `github-pages` environment after verifying that the report
directory and workflow still match `main`. To republish the latest data, choose
**Actions → Benchmark Pages → Run workflow** and select `main`.

## Results and failure diagnosis

| Artifact/output | Contents | Retention |
| --- | --- | --- |
| Actions job summary | Compact Markdown benchmark report | With the workflow run |
| `benchmark-report-<PR>-<attempt>` | `summary.md`, full Markdown/HTML and `report.json`; consumed by the comment publisher | 30 days |
| `benchmark-evidence-<PR>-<attempt>` | Raw suite/request data, logs, heap receipts, preparation identities and `execution.json` | 14 days |
| `local-benchmark-<head>-<attempt>` | Submitted local evidence and comparison results | 14 days |
| `benchmark-controller` | Trusted compiled controller, reused by downstream-job retries | 30 days |
| `failed-test-diagnostics` | JVM test XML and Gradle build output | 7 days |

Start with the failing job and its report errors, then follow the retained evidence.
For interrupted benchmark runs, missing completion evidence is itself a failure; a
successfully rendered report does not imply the checks passed. Local reproduction and
report re-rendering commands are in the [benchmark README](../../benchmark/README.md#running).

## Release and dry-run behavior

`publish.yml` validates the `v`-prefixed SemVer tag before publishing jobs run. Maven
publication and the four Linux/macOS binary builds follow validation. The release job
collects binaries, builds the JVM JAR and the standalone JS frontend binaries, verifies assets and renders the Homebrew formula.
Docker and Homebrew jobs consume those release assets.

Tag pushes and `repository_dispatch: publish` are real publication paths: Sonatype, GitHub Packages,
GitHub Releases and container registries can be updated. Stable releases also update
the Homebrew tap; prereleases do not update the tap or the Docker `latest` tag.

Manual `workflow_dispatch` is a dry run from the selected ref. For example:

```sh
gh workflow run publish.yml --ref <branch> -f tag=v2.11.4
```

The supplied tag stamps the version and need not exist. Dry runs publish Maven artifacts
only to the runner's local repository, retain `release-<tag>` as an Actions artifact,
install/test the rendered formula locally, and build both image architectures with
`push: false`. They do not publish to Sonatype or GitHub Packages, create a GitHub Release, update the tap
or push container images. These remote publication steps are not validated by a dry run.

The GitHub Packages Maven job depends only on tag validation. It publishes the existing
five `mavenJava` publications (`core`, `ir`, `cypher`, `sootup`, `webgraph`) using
`GITHUB_TOKEN` and `packages: write`, without Sonatype or GPG credentials. GitHub
Packages builds and publication, release asset builds, and all dry runs remain mandatory. Only the real Sonatype publication step (including its Sonatype-specific
credentials and signing) may fail with a warning and job summary while retaining its original error logs. GitHub Packages and release assets
run independently; a successful workflow does not alone confirm Maven Central availability.

The GitHub Packages dry run executes the actual
`publishMavenJavaPublicationToGitHubPackagesRepository` tasks with
`-PgithubPackagesLocalRepository=<local-directory>` forcing a `file:` repository and
no publication credentials. `verifyGitHubPackagesLocalPublication` discovers every
`mavenJava` publication and checks its POM coordinates, JAR, sources and javadoc,
resolving SNAPSHOT filenames from repository metadata. It does not substitute
`publishToMavenLocal` for the GitHub repository tasks or validate remote authentication.

## Maintaining workflows

Keep workload settings in the benchmark controller/JVM code and local evidence
rules in the checker. Keep reusable CI logic in the helpers. Workflows describe
dependencies, environments and artifact movement.

All of `.github/` is covered by [`CODEOWNERS`](../CODEOWNERS). Keep owner-review and
required-check rules enabled in repository settings, and preserve check names referenced
there. Update this index when adding, removing or changing a workflow's responsibility.
