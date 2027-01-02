# Multi-graph benchmark reports

[English report](https://johnsonlee.io/graphite/) · [中文报告](https://johnsonlee.io/graphite/zh/)

The [Pages workflow](../../.github/workflows/benchmark-pages.yml) tests and renders English,
Chinese, three CSVs and the public JSON in every relevant PR. A push to main publishes them
together. No browser scripts, API keys or local cache are needed to view the reports.

## Reading the four-page overview

Print the summary and the three stages. Expand the web report for tables and downloads.
Each bar covers one full build and save. The two writers share a zero-based seconds
scale. Original runs and repeats have separate labels. Background activity prevents a ranking.
Open details.html or zh/details.html to print all tables, including each query block.
Startup and query charts each use a common scale within their page. Startup to ready
is a separate process. The first batch is already included in startup through first
completion, and request P95 is not a duration to add to the total.

## Update just the data

| File | Contents |
| --- | --- |
| [sources.json](data/sources.json) | Reviewed open-source project names, versions, licenses, upstream URLs and source SHA-256 |
| [matrix.json](data/matrix.json) | Public groups, per-graph counts, three measured revisions and binaries, per-block resources and all 20 pressure latencies per case |
| [probes.json](data/probes.json) | Direct Android build failures, linked to the public sources by ID |
| [native.json](data/native.json) | Independent direct AAR and DEX graphs, fixed writer, matched reader binaries, signature checks and per-block results |
| [apk.json](data/apk.json) | Independent large APK workload, numeric graph sizes and aggregate measurements only |

For the same workload and inputs, replace the corresponding measurement file. The matrix pins
the exact bytes of the source inventory. A changed inventory requires new measurements. Changing reader
builds requires updating both the matrix and direct Android data. Keep the three experiments
separate even if their revisions match. Only measurements with the
same protocol, session, source files and graph set belong together.

Use Python 3.11 or later from the repository root.

```sh
python3 -B -m unittest discover -s benchmark/pages -p 'test_*.py'
python3 -B -m unittest discover -s .github/scripts/benchmark -p 'test_*pages_archive.py'
site=$(mktemp -d)
python3 -B benchmark/pages/build.py --output "$site"
```

Open `index.html` or `zh/index.html` in the output directory. Use a fresh directory. The generator
refuses nonempty destinations to prevent stray files entering the published artifact.

The previous [observatory deployment](https://github.com/johnsonlee/graphite/actions/runs/38744588786)
lives only on Pages. The deploy job first reads its archive URL. On the first migration only,
a 404 there permits reading the old homepage. A pinned SHA-256 must match before building
with `--archive`. Failure stops publication. Local builds and PRs run entirely offline and omit
the archive link by default. Historical data has no current acceptance standing.

## Open-source inputs

The input is the released artifact or the sources at the indicated tag. Review the upstream
license before adding a public name, version or link. Source URLs and digests are published
only for approved open projects. The collector reads existing saved directories at
`$CORPUS/<family>/<id>/v3` from the stable writer. Generate each graph separately for
correctness. Time only complete multi-graph sets. Retain all original build receipts locally.

| Input | Preparation and coverage |
| --- | --- |
| JAR and class directory | Use the complete binary JAR or unpack its non-module, non-META-INF class files. |
| Nested JAR and WAR | Include application bytecode. For Data Flow, Halo and Jackrabbit select `spring-cloud-dataflow-server-core-2.11.5.jar`, `spring-core-7.1.0.jar` and `jackrabbit-jcr-server-2.22.0.jar` respectively with `--include-libs --lib-filter NAME --dependency-artifacts NAME`. Wicket uses the web application classes. |
| APK | Build Aegis and Amaze with the Android SDK. Check class ownership against each DEX, including secondary DEX files. |
| AAR and standalone DEX | Probe the two original AARs and each APK's primary DEX directly. On the pinned main the AAR builds are empty and standalone DEX fails. Keep both failures visible. Measure the separate `classes.jar` controls under `aar/<id>/v3` only. |
| JavaScript | Use the matching release frontend. Analyze lodash.js, dist/vue.global.js, dist/acorn.mjs, dist/magic-string.es.mjs, build/three.cjs, index.cjs, Rollup dist and RxJS dist/esm from the pinned npm distributions. Unpack the resulting archives. Never run third-party package scripts. |
| SwiftPM | Build Swift Numerics and the Collections target with indexing enabled. Use the package manifest or its parent directory. |
| Xcode | Build Swinject-macOS and ReSwift-macOS projects, SwiftyJSON macOS and Alamofire macOS workspaces. Use Xcode 27.3, Swift 6.4.4, macOS deployment target 14.0. |
| Compiler index and sources | Use the Clang indexes of JSONModel and YYModel, plus Swift System and Argument Parser. Objective-C declaration-only graphs with no edges do not supply the required two edge-bearing graphs. |
| Graph IR | Generate real IR with the Apple frontend from SwiftFormat and xcbeautify. Import complete streams. The Apple inputs use the v2.19.0 Apple frontend, Swift 5.10 outside Xcode, and separate main and stable JVM imports. |

Build JAR-family and Apple imports with at most 4 GiB JVM heap, APKs with 8 GiB. Record the
stable JVM build metadata in `v3.built.json` beside each graph with `tool` equal to `stable.jar`
and `source` containing the public fields, using `aar` for the extracted control. Record
the source rows for the other two frontends in `v3js.json` and `v3apple.json` under the corpus
root. Validate the saved graph against the input before generating these receipts.

The trusted local build receipt carries `pins` with the three full commit SHAs under `stable`,
`head` and `main`, plus `stableTag`. Its `identity` maps each of `stable.bin`, `head.bin`
and `main.bin` to the SHA-256 of that executable. See the measured build names below for each
column. Do not publish the receipt or its local fields.

```sh
python3 -B benchmark/pages/collect_matrix.py --corpus "$CORPUS" \
  --sources benchmark/pages/data/sources.json --receipt "$SESSION" \
  --stable "$BIN/stable.bin" --head "$BIN/head.bin" --main "$BIN/main.bin" \
  --out "$NEW_RUN"
cp "$NEW_RUN/matrix.json" benchmark/pages/data/matrix.json
```

Use `--check` and a separate empty output path for correctness only. Each query groups
by graph and counts nodes, methods or directed relationships. Readers must agree with
registry counts, complete row order and graph provenance. At least two distinct graphs
must contribute results per query. Every measured process pre-reads the same files,
starts a fresh mapped server and uses four clients. All requests target the entire group.
The three blocks rotate stable/comparison/main, comparison/main/stable and
main/stable/comparison. A first use and two warm-ups precede the 20 pressure requests
per case. P50 and P95 take the 10th and 19th sorted measurements in each block, then
average equally. The collector audits the raw successful responses and exit records
before exporting. `matrix.csv` retains individual blocks and means. CPU and peak process
RSS cover the entire server process. Keep full responses and all failed runs locally.

## Direct Android inputs

[The AAR and DEX fix](https://github.com/johnsonlee/graphite/pull/303) supplies a separate
writer at `7ee18dccba95ad4d250a6855dba0307da5041ea1`. The unchanged main writer's failures
stay in `probes.json`. The supplementary experiment measures **readers**, with the same
commits and binary hashes as `matrix.json`. Its saved graphs, blocks and results are independent.

1. Store each original public package as `$PACKAGES/<id>.aar` or `$PACKAGES/<id>.apk` using
   the ID, URL and SHA-256 in `sources.json`. The collector reads the unmodified AAR or
   extracts the primary `classes.dex` byte for byte. Secondary DEX files belong to the APK control.
2. Use JDK 17 and the Android SDK. Build the fixed writer with `:query:shadowJar` from a
   clean checkout. Record its full commit and the SHA-256 of
   `frontend/jvm/query/build/libs/graphite.jar` in a trusted private JSON receipt with string
   fields `revision` and `sha256`. Keep this receipt with the artifacts.
3. Prepare control graphs with the matrix main JVM writer. Use `build INPUT -o GRAPH` on
   the extracted `classes.jar` or the **whole** APK, adding `--android-sdk "$ANDROID_SDK_ROOT"`
   for APK. Place each graph at `$CORPUS/{aar,apk}/<id>/graph` and its verified source and
   writer receipt beside it in `graph.built.json`, as above with `tool` equal to `main.jar`.
   Cap both preparation and direct builds at 4 GiB for AAR/JAR and 8 GiB for DEX/APK.
4. Use the matching reader executables, a new output path and a quiet machine. Add `--check`
   for build and correctness checks alone. This command never times individual graph builds.

```sh
python3 -B benchmark/pages/collect_native.py --corpus "$CORPUS" --packages "$PACKAGES" \
  --writer "$WRITER_JAR" --writer-receipt "$WRITER_RECEIPT" --android-sdk "$ANDROID_SDK_ROOT" \
  --stable "$BIN/stable.bin" --head "$BIN/head.bin" --main "$BIN/main.bin" \
  --out "$NATIVE_RUN"
cp "$NATIVE_RUN/native.json" benchmark/pages/data/native.json
```

The collector compares the complete multiset of method owners, signatures, erased and generic
return types and generic parameters against the controls. The APK check filters by classes
defined in the primary DEX. A digest covers sorted JSON rows with sorted keys and a newline
after each row. Only the public package and payload hashes, counts and matching signature
digests enter the report. Keep permissions, full command lines, method rows and raw responses
private.

All three readers follow the rotating schedule above when supported. Only a stable reader
rejecting every graph's v4 node header with the precise unsupported-version error qualifies
for N/A. Each graph is probed first in a multi-graph launch. Then comparison/main and
main/comparison run in two equally weighted blocks. The same four-client, 20-request,
full-response, per-block percentile and resource rules apply. The original counts and
pressure samples stay separate from v3 controls. `native.csv` shows blocks and means.

## Large APK series

Keep every input private unless its open-source status is independently verified. Never
publish file names, package IDs, local paths, per-input hashes, queries containing private
values or raw responses. Only numeric sizes are allowed for an individual graph. Use
`--build-interference` if other jobs overlapped construction, otherwise use
`--no-build-interference`. Retain all samples. The optional `--comparison-source` accepts
a reachable main ancestor only if its backend, CLI and frontend trees match the measured
comparison commit.

```sh
python3 -B benchmark/pages/export_apk.py "$ARCHIVE" --build-interference \
  --output benchmark/pages/data/apk.json
```

The importer verifies archive checksums, graph totals, pinned sources, ordered metrics,
receipts and request completeness. It recomputes per-case nearest ranks. The original
producer still has to verify correctness and provenance. Five graphs, eight queries,
four clients and the declared schedule belong to this particular experiment. Shared v3
and newer v4 graphs stay separate. A missing supported comparison blocks acceptance.
A reader that cannot open a format has no result there. Construction repeats remain
separate. Neither diagnostic changes the official benchmark gates or promotes a baseline.

## 更新中文报告

同一套样本重新测试后，更新对应的 JSON 即可。公开样本的名称、版本、来源、许可及校验值由
`sources.json` 管理，更换样本必须重测。每组至少有两张真实图为每条查询提供结果。
`matrix.csv` 并排显示各版本和每轮原始分位数，`comparison.csv` 单独保存大型 APK 试验。
保留原版直接建图失败记录，禁止将空图计入成功。独立修复版读取 AAR 原包和 APK 的首个 DEX，
与提取出的 classes.jar 和完整 APK 中对应的方法签名比对。只把验证通过的两组多图查询计入
`native.json` 与 `native.csv`。同一组的所有图都被稳定版明确拒读 v4 节点文件时，才将该列标为
N/A 并对另外两个版本交换顺序测量。更换读取端时，原生组与主表需要一并更新。
非公开样本只导出图规模。
不要提交原始输入、机器路径、请求内容或私有报告。合入 main 后，工作流自动发布两种语言、
CSV 和允许公开的数据，并保留经核验的历史页面。诊断不能代替正式多图性能验收。

## Identify the measured products

The December 30, 2026 records describe three separate diagnostics. Never relabel a
historical reader with a current branch name. The matrix and direct Android receipts
pin the same reader binaries. The private APK export pins commits but omits binary hashes.

* Graphite v2.19.0 release supplies the shared public v3 graphs.
* PR #300 uses
  the product sources immediately preceding the backend optimization.
* main includes the graph loading and Cypher optimizations. It
  changes storage, query execution and graph replacement. Its frontend and
  command-line source match the other development build. The PR base was not measured.
* PR #303 supports direct AAR and standalone DEX input. It wrote
  the direct Android graphs. Its results stay separate from the extracted controls.
* The APK export does not identify the writers of the saved v3 and v4 sets.
  For construction the exporter verifies one release writer and one development
  writer. Group repeated observations by writer within each block, without
  inferring execution order. The construction rows in comparison.csv retain
  raw observations. Leave reader and difference columns blank for these rows.

Verify the historical names in a clone retaining the measured objects.

```sh
git rev-parse v2.19.0^{commit}
TZ=Asia/Seoul git show -s --date=iso-local --format='%H %cd' 70f908cf 649bb717 e5ac88c0
gh pr view 300 --repo johnsonlee/graphite --json baseRefName,state,mergeCommit
git show -s --format='%H %s' 649bb717 696bdd70 43ad64ce e5ac88c0 7ee18dcc
git merge-base 649bb717 e5ac88c0
git diff --exit-code 696bdd70 649bb717 -- backend cli frontend
git diff --stat 649bb717 e5ac88c0 -- backend cli frontend
```

Verify new identities before extending the full revision bindings in model.py
and writer checks in build.py. Unrecognized pins stop generation before any output.
The CSVs use English product names. Signed differences name the minuend first.
