# APK benchmark reports

[English report](https://johnsonlee.io/graphite/) · [中文报告](https://johnsonlee.io/graphite/zh/)

The English page, Chinese page and comparison CSV share [one public data file](data/apk.json).
The [Pages workflow](../../.github/workflows/benchmark-pages.yml) reads it at build time.
The pages are static, work offline and do not contact GitHub or a local benchmark cache to
retrieve measurements. A data change in a PR runs the tests and renders a preview on the runner.
After the change reaches main, Actions publishes the whole site to GitHub Pages.

## Update the report

For the same APK protocol, update only `benchmark/pages/data/apk.json`. With a completed
local APK archive, run the following from the repository root using Python 3.11 or later.
Choose `--build-interference` when other jobs affected construction or
`--no-build-interference` when they did not. Retain all samples in either case.

```sh
python3 benchmark/pages/export_apk.py "$ARCHIVE" --build-interference \
    --output benchmark/pages/data/apk.json
python3 -m unittest discover -s benchmark/pages -p 'test_*.py'
site=$(mktemp -d)
python3 benchmark/pages/build.py --output "$site"
```

Open `index.html` or `zh/index.html` in the output directory. Use a fresh directory per build.
The generator refuses nonempty destinations so other files cannot leak into the artifact.
The CSV uses milliseconds for query and startup times, seconds for construction and CPU, and
MiB for peak RSS. Each page also links the validated public JSON and the
[October 2026 observatory](archive/2026-10-15.html). That self-contained archive preserves
the previous [Pages deployment](https://github.com/johnsonlee/graphite/actions/runs/38744588786)
byte for byte. Its historical measurements have no current performance acceptance standing.

## Evidence boundary

Keep the local archive private. The importer reads the APK experiment's checksum manifest,
pinned sources, graph totals, session and audit records, metrics, responses, per-arm query
receipts and build summaries. It checks request completeness and recomputes the per-case
nearest ranks. The optional independent repeat is a separate series. The importer assumes
the local five-APK experiment's exact measurement schedule and input layout. A checksum
manifest checks consistency within an archive. The original producer must still verify
correctness and provenance. Do not use a real64 cache, a PR report or single-graph results
as a substitute for this dataset.

The public schema contains counts, the run date, stable tag, three complete Git revisions,
a construction interference flag and ordered arrays for each metric and revision. In
`series`, v3 uses all three revisions. The v4 group can omit stable when unavailable.
Each block index identifies one set of interleaved measurements in a single session.
The input stores build-save in milliseconds. Every query has a first response and two
warm-ups outside the 20 pressure samples. P50 and P95 are the 10th and 19th ordered
sample within each block, then averaged with equal weight. A missing comparison stays
unavailable. Never replace it with zero. The public build checks shape and consistency,
and cannot independently re-audit private requests.

When introducing new workloads, measurement boundaries or schedules, update the schema,
import checks, translations and tests together. The site does not run a benchmark,
change acceptance gates or promote baseline evidence.

## 更新中文报告

同一套 APK 压测只需更新 [apk.json](data/apk.json)。在仓库根目录运行上面的命令，
从本地归档导出允许公开的数值。若建图期间存在其他任务干扰，使用 `--build-interference`，
否则使用 `--no-build-interference`。完整归档、请求内容和本机路径请保留在本地。

提交数据变更后，PR 会验证并生成两个语言版本。合入 main 后自动部署英文首页、中文页、
三版对照 CSV 和公开数据。共享图和新版图分开计算，补测单列。报告用于诊断，不能替代正式验收。
