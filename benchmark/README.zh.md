# Graphite benchmark 控制器

[English](README.md) · 简体中文

`graphite-benchmark` 是 Cargo 工作区中仅供开发使用的二进制程序。它在同一台机器上对 base/head
执行相同的工作负载，并将统一的结果模型输出为 JSON、Markdown 和 HTML。
托管任务检查正确性、覆盖完整性和 OOM，计时仅供参考。
影响建图、加载或查询的改动还需[提交本地压测证据](#提交本地压测证据)，分别与两条基线比较。
夹具身份、堆上限、采样次数、并发度和验收规则均不支持通过 CLI 或环境变量覆盖；
修改协议必须修改经过审查的 Rust/JMH 源码。

[Pages 双语报告](pages/README.md#更新中文报告) 展示独立的多图实验，不能作为 PR 的验收证据。

## 执行流程

`run` 负责完整流程；workflow 无需拼装各阶段输入，也不在命令之间传递源码 SHA。
控制器会在安装可信测试框架之前读取两侧已提交的身份。内部包含以下阶段：

1. 准备阶段使用同一套可信前端测试框架，构建产品的 merge-base 和精确的 PR head。
   Gradle 解析四个固定版本的真实 JAR；控制器校验其 SHA256 和文件大小。
   编译器及构建工具的耗时属于准备开销，不计为图构建性能。
2. JVM 阶段通过真正的 JMH 执行 `Fixture64BuildBenchmark`：每个版本启动一个 fork，
   不预热，执行一次 single-shot 调用。该调用将四个 JAR 各分成 16 片，构建并保存 64 个独立图，
   保留原有的资源、语义、持久化索引和回读断言。它从不恢复已保存图的缓存。
   独立的 JMH fork 还会构建并保存完整的 Tika、Hive 和 Kotlin 编译器 JAR，
   保留历史节点数、边数、方法数、调用点数以及映射回读断言。
   这些完整 JAR 用例仅用于正确性和 OOM gate；其单图耗时不是性能证据，不出现在对比表中。
3. 原生阶段用各版本自己保存的图启动对应版本的生产 Rust server。
   它检查源文件及分片身份一致，完整读取并校验响应，然后执行固定的 real64 压测方案。
   查询及完整结果必须一致，除非可信控制器中已事先批准一项精确的语义变更。
   不使用 JVM 查询 benchmark 代替 Rust server 的测量。
   另一个独立的 real64 server 对两侧版本检查四个并发常量查询、完整结果、指标计数、非法输入及
   精确的恢复结果。必需的 head 版本 Rust 路由测试以确定性方式检查拒绝、超时上限和许可释放。
   这些正确性检查不贡献任何耗时样本。
4. 报告阶段要求同一对 base/head 恰好有一份前端结果和一份原生结果。
   缺失、取消或失败的工作不能视为 PASS。耗时条目始终为 `REPORT_ONLY`。

JMH 启动器及其 fork 对 JAR 夹具明确使用 G1 和 4 GiB 堆。
Java agent 检查实际的 `MemoryMXBean.getHeapMemoryUsage().getMax()`，而非只检查命令行文本。
APK 的固定策略是 8 GiB；当前 real64 工作负载由 Android-all、Tika、Hive 和 Kotlin 编译器的
**JAR** 组成，不包含 APK。APK 夹具发布及 APK 工作负载接入不属于本次变更。
Linux cgroup OOM 计数器及进程退出状态补充 JVM 堆检查。宿主机 OOM 表示运行失败，
不代表配置的 Java 堆上限被突破。发生 OOM 后不会增大堆重试。
`-XX:+ExitOnOutOfMemoryError` 有意使 benchmark 比生产环境的 SootUp 恢复处理更严格：
即使某次 OOM 在生产环境中可以被捕获并跳过，也会终止 benchmark 并使 gate 失败。
固定使用 G1 可让启动器及 fork 的有效堆检查保持一致。

## 运行

使用三个专用 checkout：产品 base、产品 head，以及可信控制器/测试框架。
`run` 将可信 JMH 源码及共享的完整 JAR 断言覆盖安装到两个产品 checkout 中，
产品实现仍分别来自各自的版本。源码 commit/tree、产品内容身份、可信测试框架版本及已安装文件的哈希
记录在 `<output>/prepared/preparation.json` 中。
从可信 checkout 构建 CLI，在它的父目录运行准备过程，确保输出不会修改可信源码树。

每个产品 checkout 必须使用独立的实体 `target` 目录。准备阶段将 `CARGO_TARGET_DIR`
设置为该 checkout 的 `target`，覆盖继承的环境变量。允许复用各自独立的缓存；共享或
符号链接重定向的 target 根目录（包括通过父目录别名重定向）会在任何准备命令和写入之前被拒绝。
跨版本共享 Cargo target 可能错误复用指纹，把基线可执行文件当成候选产物。
可以共享下载依赖缓存，但不能共享 target 目录。准备证据的 `nativeTargetDirectories`
字段记录解析后的目录路径。

```sh
cd /work
cargo build --release --locked --manifest-path trusted/Cargo.toml -p graphite-benchmark
/work/trusted/target/release/graphite-benchmark run \
  --base-source /work/base --head-source /work/head --harness-source /work/trusted \
  --output /work/benchmark-run

# 从保留的同一份证据重新生成报告，也适用于运行中断之后。
/work/trusted/target/release/graphite-benchmark report --run /work/benchmark-run
```

托管验收环境为 Linux、cgroup v2、JDK 17 和 Rust。
其他平台的本地诊断运行不能提供 Linux 宿主机 OOM 证据。
失败时会保留输出；再次运行必须使用全新的输出目录。
目录包含 `prepared/`、`results/` 和 `report/`；`execution.json` 记录完成状态及编排错误。
准备失败、完成证据缺失或任一 suite 失败，都会使最终报告失败。
workflow 始终在单独的步骤中从保留的证据重新生成报告，避免控制器被终止后意外生成通过报告。
不需要签名密钥、服务或独立 benchmark 机器。

## 托管计时协议

当前主分支的查询目录包含 73 个多图用例。每个版本都使用全新 server，
执行一轮完整的 oracle 校验，每个用例预热两次，再以四个 worker 为每个用例执行二十次测量请求。
请求按轮次交错执行。压测 p50 低于 100 ms 的用例会额外执行四十次独立请求；
这是固定的采样规则，不是通过阈值。独立请求与并发结果分开报告。
如果只有一个版本符合独立采样条件，报告不会编造配对差值。

每个用例分别报告按 nearest-rank 方法计算的 p50/p95，不合并不同查询用例的样本。
延迟边界止于完整 HTTP 响应体读取完毕；响应校验、哈希计算和产物写入保留为该延迟之外的客户端周期诊断数据。
分别报告 registry-ready 耗时，以及从启动到首轮完整 oracle 校验结束的耗时，让延迟初始化成本保持可见。
JMH 构建结果包含完整的可用图保存及回读边界。

每项对比都展示 base/head 毫秒值、绝对差值、百分比、方法及样本数。
基准值为零时，百分比变化没有定义。缺失或不可比较的值标为 `UNAVAILABLE`，绝不记为零。
托管 runner 的耗时是受环境噪声影响的观测值，不能证明性能回归验收通过或性能已经恢复。

## 本地基线缓存

在 macOS 或 Linux 的产品工作树中运行已审查的控制器。需要已登录的 GitHub CLI、支持
`merge-tree --write-tree` 的 Git、tar 和统一的 Rust 工具链。程序会构建并运行选定提交的代码，
请在受控主机上使用可信版本。先提交待测改动，未提交的工作树内容不会参与构建。

```sh
# 日常筛查。即使缓存为空也只测当前 HEAD。
graphite-benchmark local-baseline --manifest /data/real64/graphs.tsv \
  --conditions '机器 A，接入电源，固定电源策略，无竞争任务'

# 同轮交错实测，同时建立或刷新本地基线。
graphite-benchmark local-baseline --manifest /data/real64/graphs.tsv \
  --conditions '机器 A，接入电源，固定电源策略，无竞争任务' --formal
```

日常筛查默认使用 regression。**正式查询验收必须同时覆盖 regression 的 73 例和原版 complex 的 6 例**。
使用 `--formal`，不指定 `--workload`。在同一把锁下固定版本、构建、主机和 64 个图，
两个工作负载各跑六种排列，分别报告结果。每例由四个客户端完成首轮校验和两次预热，
regression 压测 20 次，complex 压测 100 次。只有 regression 在压测 p50 低于 100 ms 时追加 40 次单客户端请求。

单独刷新某个工作负载的筛查基线时，把原来的 `--formal --workload NAME` 换成以下诊断命令。
支持 regression、complex、mixed 和两种 distinct 变体。

```sh
graphite-benchmark local-baseline --manifest /data/real64/graphs.tsv \
  --conditions '机器 A，接入电源，固定电源策略，无竞争任务' \
  --diagnostic --workload complex
```

将两个完整运行目录和最终的 `*-query-pair.json` 清单一起保留。
运行 `graphite-benchmark verify-query-pair /path/to/run-ID-query-pair.json` 离线核对两组证据。
只有两组数据均完整、可比且资源检查通过，才会生成清单。本地正式查询验收需要两组负载的完整证据，运行总数从 18 次增加到 36 次。
若两组采集均完成但控制器拒绝配对，打开控制器输出的两份 `report.json`，分别查看
`comparisons.main.metrics` 和 `comparisons.stable.metrics`。标为 `comparable: false` 的记录
保留各组原值和原因，不计算差值。没有配对清单就不能正式导出或提交 CI 证据。

单份正式报告仍须配对清单。三方单负载诊断在计划和报告中写入 `formal=false`、`diagnostic=true`，
可刷新筛查基线，候选结果不能晋升。日常筛查的两个标志均为 false。
仍需独立审核延迟、主机条件和其他门槛，不能凭清单或命令成功判定验收通过。

保留相同的原始持久化数据和来源清单，准确记录主机条件。工具无法排除后台竞争、电源切换和休眠，
受影响的样本应单独留存。

运行开始时固定上游 main，排除草稿和预发布版本后按 GitHub 的 `publishedAt` 选择最近发布的稳定版。
即使是旧分支的维护版本，也按发布时间选择，不按版本号或与 main 的祖先关系筛选。由 main 锁定依赖的发布版
`local-query` 控制器以 measure 模式启动全新服务器。各版从对应 Git 树独立构建，使用独立的
target 目录、相同的主机目标和默认特性。允许复用校验过的可执行文件。正式测量时，如果 HEAD
缺少 main 的最新提交，先生成临时合并提交，工作树不变。以 M 代表 main、S 代表稳定版、H 代表
候选版，依次执行 MSH、HSM、SHM、MHS、HMS、SMH 六组，覆盖所有顺序。所有数据均为本轮新测。
任何一轮不完整、完整类型化响应不一致或输入漂移都会中止。遵循[兼容性规则](../CONVENTIONS.md#local-benchmark-baselines)，例如 v2.19.0 用共享 v3 数据做三方对比，v4 单独与 main 对比。

命令输出报告路径，位于 `$(git rev-parse --git-common-dir)/graphite-local-baselines-v1/runs/`。
保留整个目录，包括版本、预先声明的测量方案、原始请求、就绪与资源记录及失败时的部分结果。
分别查看 `report.json` 的 `comparisons.main` 和 `comparisons.stable`。差值为 HEAD 减基线。
每组按用例取最近秩 p50 和 p95，再报告等权组均值、配对差值和观测范围。首轮耗时与热请求分列。
独立检查压测 CPU、加载和查询进程峰值。回归用例的压测 p50 低于 100 ms 时，追加 40 次单客户端隔离请求。
分别对照每个基线，保留全部六组数据。隔离任务不同的情况下，受影响的隔离分位数以及查询进程
全生命周期 CPU 和峰值 RSS 标为不可比，缺失值记为 null。保留压测、独立加载等其余可比项。
不得挑选部分组计算差值。控制器拒绝生成正式配对清单时，仍可使用原始报告诊断。

报告保留起始版本，并在 `observedRefs` 记录结束时的版本。引用移动不影响已完成的测量，使用时需检查时效。
日常结果为非配对筛查。检查 `pins.mergeBase` 和 `comparisons.main.behindMain`。如果 HEAD 落后于 main，差异也包含缺失的上游改动。
只有版本、二进制、控制器、工具链、主机条件、工作负载、协议与输入校验均匹配时
才使用缓存。缺失会明确标注，完整类型化响应不一致会报错。合入后首次匹配的日常运行会自动核实 GitHub
合并记录、原始 HEAD 和对应的托管压测门禁、第一父提交、实测代码树与构建。只有正式测量完整且 CPU
与峰值 RSS 分别满足限制，才允许将候选数据用作 main 筛查基线。更新前重新核对版本，加锁并原子替换索引。
稳定版始终绑定已发布的标签。证据不足时需重新正式测量，无需手动晋升或配置 webhook。

该入口覆盖加载和已保存图查询。成功退出仅表示已完成采集，不代表通过[性能验收](../AGENTS.md#performance-regression-tradeoffs)。
正确性、稳定性、构建、在线换图、退化前基线与托管 CI 等原有门禁仍需独立验证。

## 提交本地压测证据

所有 PR 都执行托管检查。CI 对照目标分支最新提交检查完整差异，包括删除的路径。
仅修改已知文档或基准工具时无需本地产品压测。未知路径需要证据，基线缺失或过期时检查失败。

涉及产品的改动须用 `--formal` [重新完成两组正式测量](#本地基线缓存)，不指定工作负载。
保留两个运行目录及配对清单。使用包含上游 main 提交和稳定版标签的完整克隆，检出实测的 PR head。
需要 Python 3.10 或更高版本、已登录的 GitHub CLI 和 PATH 中可信的 `graphite-benchmark`。
将 `origin` 换成 PR 源分支所在的远端。

```sh
pair=/path/to/run-ID-query-pair.json
out=$(mktemp -d)
evidence="$out/real64.json.gz"
python3 .github/scripts/benchmark/local_export.py "$pair" "$evidence"
python3 .github/scripts/benchmark/local_gate.py "$evidence" --output "$out/comparisons.json"
# 上传前确认导出内容可以公开。
bash .github/scripts/benchmark/submit-local.sh "$evidence" origin
```

导出文件保留请求耗时和资源记录，主机和运行条件只保留哈希，省去本地路径和响应体。
只上传可以公开的数据。CI 校验提交的数据并重新计算各项对比结果，无法独立核实执行者和机器的实际运行条件。

先提交证据，再推送 PR 分支。脚本只将 `real64.json.gz` 单独提交到源仓库的
`benchmark-evidence/<PR head 完整 SHA>` 分支，以快进方式更新该分支，保持实测提交不变。在 PR 中链接证据，
列出两组对比。若同一 head 稍后才补交，可重跑失败的 job。HEAD、上游 main 或所选稳定版发生变化时必须重新测量。

`benchmark-local-evidence` 核对全部 36 次运行，分别与 main 和稳定版比较。
六个原版复杂查询每例使用四客户端并发请求 100 次，无隔离采样，结果与回归负载分开报告。
每组对 73 个用例逐例取四客户端并发压测的 20 次请求和符合条件时的 40 次单客户端隔离请求，
分别按最近秩计算 p50 和 p95。`comparisons.json` 保留等权均值、全部配对差值与观测范围。

下列 CI 区间判定与 100 ms 采样门槛分开。回执中的 `performanceAcceptance` 为 false。
即使区间未判失败，仍须复核各组原值、配对差值和范围。均值上升本身不足以判定回退，区间不确定也不能证明恢复。

查询延迟的上限为 `limit(t) = t + max(100 ms, 0.05 × t)`。设 H 和 B 分别为候选版和基线的六组观测值。
这条规则适用于并发和隔离采样的各分位数、每例首次请求以及 `throughFirstUse.wallMs`
（从服务器启动到首轮最后一条响应校验完毕）。

| 判定 | 条件 | CI 处理 |
| --- | --- | --- |
| PASS | `max(H) ≤ limit(min(B))` | 在容差内 |
| FAIL | `min(H) > limit(max(B))` | 阻止通过 |
| INDETERMINATE | 其他情况 | 单独告警，不阻止通过，也不计为改善 |

- 若某回归用例的六组基线并发 p50 均低于 50 ms，则用隔离 p95 判定尾延迟。
  并发 p95 只检查因慢请求而排队的影响。设 P 为基线并发 p95 的最大值，上限为
  `max(2 × P, P + 250 ms)`。候选六组全部超限才失败，部分超限单独告警，均未超限则通过。
  这项分类不改变采样数量。
- 加载和压测阶段的总耗时保持零容差。候选最快一组仍慢于基线最慢一组即失败。
  两组序列完全一致或 `max(H) ≤ min(B)` 时通过，其余情况记为不确定。
- 每项 CPU（用户态与内核态之和）及峰值 RSS 的均值增幅均不得超过 5%，区间重叠、
  延迟下降和其他资源节省都不能抵消超限。
- 证据缺失、失败、过期或不可比较（含隔离用例不一致）均阻止通过。日常筛查缓存不能替代正式测量。

构图和其他受影响的工作负载仍需单独验证。

## 本地已保存图查询诊断

[查询路径矩阵](query-paths/README.md) 列出逐例执行路径证据。独立的 real64
`--workload mixed` 将高扇出、深层遍历和数据倾斜与五条对照查询混合执行。
变更查询集或执行路径时，请重新生成矩阵。

`local-query` 是使用现有可信 real64 manifest 的独立开发命令，不重新构建前端图，
也不改变 `run`、必需的 73 用例 gate 或其策略。先运行 `--mode smoke`：
四个 worker 为每个用例执行一次完整的首次使用请求，随后停止，不执行预热或压测。
失败会停止该阶段，保留每个已发出的请求及部分响应体，未发出的任务明确标为未完成；
失败不会变成通过的计时样本。

```sh
graphite-benchmark local-query --base /work/base/graphite \
  --manifest /work/graphs/graphs.tsv --output /work/discovery --mode smoke
graphite-benchmark local-query --base /work/base/graphite \
  --candidate /work/candidate/graphite --manifest /work/graphs/graphs.tsv \
  --output /work/paired-pilot --mode pilot --order ab
```

默认的 `--workload complex` 使用 `complex_aggregation_queries.json` 中的六个固定用例。
`pilot` 为每个用例预热两次并执行二十次压测请求；`measure` 预热两次并执行一百次压测请求。
两种模式都先执行首次使用阶段。`--order ba` 颠倒两个全新进程的执行顺序；
每次重复使用新的输出目录，保留独立的配对结果。不支持任意查询或样本数覆盖。
`--workload regression` 复用未修改的 73 用例目录，在 pilot 和 measure 模式下均执行
每用例二十次压测采样，压测 p50 低于 100 ms 的用例各追加四十次单客户端隔离采样。
本地回归命令不等于完整可信 CI 流程：前端、容量/恢复及专门的图作用域探测仍由 `run`
及常规测试覆盖。本地命令固定服务端超时为 60 秒、客户端超时为 70 秒，与现有 CI 超时独立。
每个请求都针对全部 64 个注册图，并完整消费响应。worker 校验并写出产物后才领取下一项任务，
因此这不是饱和负载测试。

`--workload complex-wide-distinct`（`Workload::ComplexWideDistinct`）是独立的固定六用例负载。
其中五个用例不变；co-use 改名为 `bi-dependency-co-use-wide-distinct`，仅将
`count(DISTINCT graph) AS graphs` 替换为 `count(DISTINCT caller) AS callers`。
它在同一批 real64 输入上覆盖更宽的 DISTINCT 值字典，**不代表 65 或 130 个实体图的性能测量**。
应保留完整响应中 `callers > 64`（provenance 至多64时，证明稀疏存储需要 `> 576`）的证据，
或独立执行不作延迟宣称的字典基数检查，证明覆盖了修改路径；负载名称本身不能证明字典宽度。
模式、采样次数、四个 worker 及固定 60/70 秒超时与 `complex` 一致。
两个负载的样本不能混合，也不能跨负载比较延迟。失败的基线必须保留，其百分位及配对资源比较不可用；
候选单独运行完成不能补出一个基线。

`--workload complex-dense-distinct` 保留相同六用例及 real64 图作用域。
仅 co-use 在收集 targets 后添加
`WITH graph + ':' + toString(size(caller) % 4) AS graph, caller, targets`，
按 caller 长度为每个实体图派生四个桶，不创建图，也不改变 pair 的重复次数。
DISTINCT 字典最多256个值，provenance 仍最多64个图 ID。首次使用必须完整返回并通过校验，
且至少一个 `graphs` 计数处于65至256；否则该版本在压测前失败。
`denseTierEvidence` 保留返回行数及最大 DISTINCT 计数。结合查询的上界，
这证明高位 word stride 为1至3，审阅中的候选会选择 Dense，而非 inline64 或 Sparse。
基线不必实现相同存储表示。

Dense 后续验证预先约定为：候选单独 smoke 验证查询及存储层级，再运行
**一次 AB pilot 配对，每用例20个请求**，使用冻结316基线及318候选。
复用已有 manifest 和冻结二进制，测量期间不编译。保留全部六用例、四个 worker、完整 HTTP 响应、
首次使用与预热分离、全部失败、逐用例 nearest-rank P50/P95（P95为第19个排序样本）、
压测 CPU 及查询进程整个生命周期的峰值 RSS。这是存储层级诊断证据，不是正式性能验收；
除非失败证明有必要，不增加重复轮次或百样本确认。只比较相同 Dense 负载。
固定64图的 provenance 范围不能验证另外的高 provenance 修复，也不能证明超过64个实体图的部署性能。

输入 manifest 及来源校验与 `run` 共享。执行前对所有已保存文件计算一次哈希，
每个版本结束后检查路径、大小及修改时间，并保留二进制和查询目录哈希。
两个二进制使用同一组已保存输入；改变存储格式的候选版本需要另行审查测量协议。
哈希过程会预热文件系统缓存：首次使用指全新服务的首次查询序列，
**不表示磁盘冷输入，也不表示每个请求独立冷启动**。测量时使用 release 构建的控制器，避免同时编译。

macOS 使用 `proc_pid_rusage` 获取服务进程的用户态/内核态 CPU 及瞬时 RSS，Linux 使用 `/proc`。
Darwin CPU 原始 Mach tick 按 `mach_timebase_info` 换算为秒，并保留原始 tick 和换算比例。
`wait4` 获取子进程整个生命周期的 CPU 和内核记录的峰值 RSS（Darwin 单位为字节，
Linux 的 KiB 换算为字节）。pilot/measure 额外运行只加载图的服务进程，取得加载阶段的内核峰值。
查询进程的峰值包括自身加载、首次使用、预热、压测及回归的隔离采样，
**不是可重置的压测时间窗口峰值**，不能减去加载峰值。
压测 CPU 是完整混合查询阶段前后服务进程 CPU 快照的差，不包含客户端或控制器 CPU。
资源数据覆盖固定的混合负载，不代表各个查询。快照前失败时数据不可用，不能记为零。

`report.json` 始终设置 `performanceAcceptance: false`。重复的完整带类型响应及版本间匹配的
oracle 只能建立可比性，不能独立证明语义正确性或生产负载代表性。
命令记录每个用例的 nearest-rank p50/p95 和全部失败，不能独自批准 CPU/RSS 的 5% 限制、
正确性/稳定性或生产 P95 恢复。smoke 的一次首次使用观察不是百分位分布。
不支持合成图或单图性能测量。

## GitHub 集成

`benchmark.yml` 从 PR 目标分支已记录的 base tip 构建并测试控制器，
包括该版本的 Cargo manifest/lockfile、查询目录、夹具哈希及前端测试框架。
产品对比使用 `git merge-base(targetBaseTip, head)` 与精确 head，
避免 main 上无关的已合入变更在尚未 rebase 的 PR 中被误认为回归。
这些身份彼此不同：报告发布器通过 GitHub compare API 独立获取 merge-base，
仅使用目标分支的 base tip 排除过时运行。

PR #179 有一项范围受限的引导例外，因为其目标 base 早于此控制器：
目标分支尚无控制器时，workflow 仅接受本仓库和此 PR 编号，并要求记录的最初 base
是当前目标 tip 的祖先。它使用经过审查的固定 snapshot SHA，绝不使用不断变化的 PR head。
main 新增后代提交本身不要求重新固定 snapshot；若目标分支已包含控制器，则优先使用目标版本。
固定 snapshot 仍必须能与两侧产品版本一起编译。如果 API 变化导致不兼容，替换 snapshot
需要独立审查、兼容性验证及显式更新固定 SHA。祖先关系检查不会解决 API 兼容问题。

迁移之后，普通 PR 使用其目标 base 的控制器。候选版本的测试框架变更由常规 Rust/JVM CI
检查，只有合入 base 后才会在必需的对比中生效。这防止功能 PR 通过修改 `benchmark/`
或前端测试框架来改变自己的 benchmark 策略。workflow 变更仍需所有者审查。
这不是针对恶意构建脚本的沙箱，也不声称提供执行过程的密码学证明。

必需检查 `benchmark-regression-gate` 同时要求托管配对流程和[本地压测证据检查](#提交本地压测证据)
通过。现有 JVM 单元测试、原生测试及差分检查仍由
`build.yml` 和 `rust.yml` 执行。

`benchmark-comment.yml` 从可信默认分支 workflow 使用固定版本的 Bun 运行时执行
`.github/scripts/benchmark/comment.ts`。CI 辅助脚本按职责组织在
[`.github/scripts/`](../.github/scripts/README.zh.md) 下；benchmark 执行仍由 Rust 负责。
它将产物当作数据读取，并更新一条由隐藏标记识别的 bot 评论。
更新前会检查当前 PR head/base 以及 run/attempt 身份，避免过时运行覆盖最新报告。
持有写入 token 时不执行任何 PR checkout 的代码。
PR 评论使用 `summary.md`；`report.md`、`report.json`、`report.html`、原始请求及日志均保留为产物。

原有的定时、主分支及 release tag 性能 workflow，以及它们的比较脚本均已退役。
`backend/bench/` 中的历史测量及优化日志保持不变；原脚本可从 Git 历史中获取。
本地运行环境认证和私有夹具分发暂不实施。

共享 JVM 校验代码位于 `benchmark/jvm/`：`src/main/kotlin` 包含前端 JUnit 和 JMH
复用的完整语料断言，`src/main/java` 包含 fork JVM 的堆检查及 CLI 默认配置检查。
两项 Java 检查都通过进程内的 MXBean 读取实际生效的 JVM 配置。
CLI 检查通过 `Launcher-Agent-Class` 附加到一个临时前端 JAR，
保留真实的 main 方法及干净环境下的默认执行路径；无需生成 Java 包装器或观察脚本。
`jmh-validation.init.gradle` 将可信的共享 Kotlin 源码接入被测产品版本，包括旧版本。
前端 JMH 适配器仍与前端实现放在一起。这些校验源码不会被打包进应用 JAR。

## 测试框架的 API 兼容性

可信的 Kotlin JMH 适配器及共享断言会直接针对各产品版本的 API 编译，包括 `GraphStore`。
覆盖安装的是源码，不是稳定的二进制适配层，也不会自动迁移 API。因此，构造函数、方法、
包名或签名变化都可能使准备阶段在测量任何图之前就失败。只修改功能分支中的测试框架
无法修复必需的对比，因为它会被目标 tip 的版本替换。

这类变更需要分阶段保持兼容：先合入必要的产品兼容 API，同时保留当前可信测试框架使用的接口；
再在目标分支迁移测试框架，并验证它能针对两个被比较版本编译。
功能分支应先更新到这一兼容 base，且只有可信测试框架不再使用旧 API 后才能删除旧接口。
这可能需要额外的准备性 PR 和构建。计数或响应的批准记录既不能授权编译失败，
也不能让不兼容的测试框架自动适配。

## 有意的语义变更

默认要求查询及完整的带类型响应精确相等，包括顺序、重复项、字段缺失与 null 的区别，以及来源信息。
有意的节点计数、schema 或查询修复需要遵循以下审查顺序：

1. 完成功能变更，包括常规正确性测试的预期。执行对比，保留完整响应体和
   `semantic-transitions.json`，并独立核验新行为。记录两个产品内容身份、case ID，
   以及两侧查询和响应的 SHA-256。失败的运行可能缺少完整查询证据；应先独立确认并审查
   已变化的完整 JAR 计数，再补齐缺失的查询证据。
2. 先在可信目标分支的 `src/transitions.rs` 中合入带理由的、按字面值精确指定方向的预期。
   对于完整 JAR 的图结构变化，在可信共享 Kotlin 测试框架的 `LargeCorpusBaselines` 中
   添加精确的 `(productIdentity, corpus)` 计数预期。目标分支的默认计数必须继续匹配
   其尚未改变的产品。夹具哈希、类数量、回读及语义断言仍为强制要求。
3. 按严格分支保护要求，将功能分支更新到最新目标分支；解决策略文件冲突时同时保留
   已批准的条目和功能分支的常规测试预期，然后重新运行对比。
   如果 merge/rebase 只改变两个被排除的策略文件，产品身份保持不变。
   源码树中任何其他内容变化，都要求重新计算身份，并为受影响的差异取得新的独立审查批准。

完整 JAR 的 JUnit 测试需要单独处理。`:webgraph:largeCorpusTest` 也是 Gradle `check` 的
必需任务，它直接读取 `LargeCorpusBaselines.tika`、`hive` 和 `kotlinCompiler` 的默认值，
不应用按身份索引的批准表；其基线行为等同于 `productIdentity = null`。
改变这些计数的功能，既要更新自身的默认测试预期，也要取得可信 benchmark 的批准。
默认值与批准条目都在同一份 `LargeCorpusValidation.kt` 中，因此合并策略 PR 时可能发生冲突。
应在功能分支上保留经过审查的新默认值和精确批准条目。必需的 benchmark 仍会安装可信目标分支的
文件副本，所以只修改功能分支中的副本不能批准自身变更。
新默认值合入目标分支后，如果某次对比仍使用较旧的产品 base，且其计数与新默认值不同，
还需要为旧 base 的计数提供精确批准。

这一流程需要单独的策略审查、独立证据收集、分支更新，以及再次执行完整的构建、保存、加载和查询。
后续对被排除文件之外的修改，即使只是文档变更，也可能要求重新取得与身份绑定的批准。
因此，应尽量在收集批准证据之前完成这些修改；不能为了省去额外工作而放宽计数、跳过用例，
或把构建失败视为已批准的语义变更。

`prepare` 在任何覆盖安装之前，基于已提交的 Git 对象计算产品身份：
对域 `graphite-product-identity-v2\0` 及已排序、以 NUL 结尾的 `git ls-tree` 记录
（路径、文件模式、对象类型及对象 ID）计算 SHA-256。
仅排除两个承载策略的路径：`benchmark/src/transitions.rs` 和
`benchmark/jvm/src/main/kotlin/io/johnsonlee/graphite/webgraph/LargeCorpusValidation.kt`。
在必需的配对 benchmark 中，它们由可信控制器/测试框架提供，而不是来自候选产品；
必需的 JAR 校验器也会阻止共享 Kotlin 断言进入应用 JAR。
它们的完整 Git 身份及安装哈希仍保留在准备阶段证据中。
这是一种覆盖整个源码树的身份，并非只对生产源码计算哈希：产品源码、构建文件及 lockfile、
夹具身份、查询目录、README、其他文档、workflow 及所有其他已跟踪路径均纳入计算，
包括路径、文件模式和对象 ID。即使应用行为不变，修改其中任何一项也会改变身份。
将纯批准性修改限制在两个被排除文件内，可避免批准记录引用自身哈希。
被排除的 Kotlin 文件中的默认计数变化也不会改变该身份，但仍需要审查及常规 JUnit 验证；
排除规则不意味着可以悄悄修改测试预期。将目标分支的无关变更合入功能分支后，
应重新计算两个身份，并更新所有键已变化的批准记录。

产品身份 v2 使用上述迁移后的策略路径。历史 v1 报告保留原身份，
不得将其重新解释为 v2 身份。旧前端策略路径现在与其他非策略文件一样纳入身份计算。

两张批准表初始均为空。通配符、CLI/环境变量覆盖，以及候选版本持有的预期文件都不能授权差异。
额外变化的用例，或预期查询/结果发生变化，都会导致失败。
已批准的语义变更可以通过正确性检查，但查询或响应不同会使原生耗时差值标为 `UNAVAILABLE`；
原始值及原因仍然可见。完整的 base/head commit 和 tree 身份另行保留，用于追溯来源。

## 取消与工作预算的正确性

生产 Rust server 实施并发限制和截止时间；已废弃的工作预算选项会被忽略，
客户端断连也尚未接入 Cypher 取消机制。原生网络探针对两侧版本检查成功并发查询、非法输入及恢复，
不依赖笛卡尔积查询足够慢才能占用许可或触发截止时间。
必需的 head 版本 `graphite-explore` 路由测试使用仅在测试中存在的执行屏障和已过期取消令牌，
检查四个许可被占用、第五个请求被拒绝、超时上限、四个超时响应、许可释放及成功恢复。
这些确定性测试覆盖 head 的正确性，不能证明两个被测版本都在网络探针中触发了拒绝或超时。
两层测试都不声称原生服务支持工作预算或断连取消。
现有 JVM 契约仍由必需的 `build.yml` 单元测试 job 覆盖：

- `CypherClientCancellationTest`：真实 TCP 断连会停止工作并恢复容量。
- `CypherCancellationContractTest` 和 `CypherQueryGuardTest`：执行及序列化期间的取消、
  负载下的拒绝、许可释放，以及后续执行的所有权。
- `MappedCypherBudgetTest`：持久化映射图的扫描及索引操作会耗尽预算。
- `ExploreCommandTest`：真实 HTTP 路由返回 `429/cypher_work_budget_exceeded`，随后接受恢复请求。

已删除的 `cypher-capacity` JMH job 原本仅供参考。这些行为测试仍为必需检查；
JVM 查询耗时不能替代 Rust 多图报告。

## 复杂聚合

本地正式查询验收须同时覆盖 regression 和[原版 complex](complex-aggregation-workload.md)。
六个复杂聚合用例均在全部 64 个图上执行。托管 CI 仍使用原有的 73 例目录。
两图 smoke 仅验证语义。
