# Universal schema 验收记录

[English](universal-schema-acceptance.md) | 简体中文

本记录区分冻结候选与后续修复，不表示[逻辑模型](universal-schema-logical-model.zh.md)已经实现完成。

## 当前验收状态

**尚不能合并。** 当前候选包含下述实现和检查读取修正；完整目标仍未证明完成。历史通过结果仅适用于各自记录的版本。

| 边界 | 当前结论 |
| --- | --- |
| 所需数据错误 | 节点详情、子图、C4 和 Cypher Method 访问已对实际消费的依赖返回类型化错误。共享注解／类来源访问还覆盖注解与端点接口、C4 输入收集及基于来源的身份。选择规则、普通解码和成功响应兼容性均有测试。这项有限闭合不证明全部 P1–P7 义务完成。 |
| 本地正确性 | 最新 Storage／Explore 门禁：340 + 195 项测试通过，无忽略测试，严格 Clippy、格式和生成器检查通过。未改变的 Cypher 消费路径保留此前 470 项测试证据。独立审查与源码／日志哈希核对一致。见下方共享元数据交付证据。 |
| 托管验证 | 新累计候选仍需对应版本的托管检查。此前工作流通过结果作为版本证据保留，不视为当前 HEAD 验收。 |
| 性能／资源 | 最近一次完整 real64 测量对应 `1cfac356d`：暖查询 p50／p95 通过，但首次查询成本和部分压力阶段成本未通过。之后的范围与正确性改动尚未测量。现有限额继续有效，不假定任何豁免。 |
| 构建／保存 | 独立验收仍不完整；已保存图上的查询不能证明构建／保存性能。 |
| 交付范围 | 按已记录的实现理由保留并冻结 064–069；移除 070 的独立 DISTINCT 入口，同时保留其历史候选和证据。该范围决定不授权继续扩展通用查询优化。 |
| 剩余完成工作 | 完成当前版本 CI、累计资源／性能与构建／保存验收，以及逐项交付要求审计。已有前置依赖及待用户 review 的决定仍独立存在。 |

## 共享元数据交付证据

共享注解／类来源边界复现了四项实际 HTTP 缺陷：非法注解查找键返回 200 空对象；选中的注解名／值导致 panic；实际使用的 C4 来源只返回普通工作线程错误。检查读取现将已有的类型化完整性响应传播到单图／分组注解接口、端点提取及全部 C4 构建路径。注解与来源查找索引每次操作借用并验证文本键一次；来源索引仅在首次查找时初始化。不依赖字典排序，按最后存储的文本键选择记录。不同 SID 解码为相同文本时采用该规则，是对损坏字典行为的明确修正，不再依赖二分查找任意选中一项。未选中及被覆盖的载荷保持不消费。端点提取保留原始行分类、首次匹配属性和选择性的字面量消费，每次 C4 推断只提取一次。

`Ticket::try_build` 是已有构建操作的可失败形式：保留 Building 状态的可见性，仅发布成功结果，失败时复用已有 Drop 清理与通知。不增加全局缓存、锁策略、通用格式集合限制或更严格的旧文本规则。键／字面量遍历从共享目录生成。公开的借用式查找类型标识一个不可变图中已经验证的键域，不承诺全部载荷均被消费。

全部 340 项 Storage 和 195 项 Explore 测试通过，覆盖非规范字典、重复键、选中／未选中值、实际 HTTP 错误和确定性缓存重试。严格 Clippy、格式、生成器检查及独立审查通过。15 个源码哈希和 10 个日志哈希均与保留收据一致：`/private/tmp/graphite-explorer-annotation-gate/receipt.json`。失败尝试均保留：最初的产品缺陷复现、测试期待错误的错误码字面量，以及自定义测试字典遗漏长度前缀计数。后两项是测试修正，不是产品回退。操作内查找索引的成本尚未测量；这些结果不构成性能验收。

## 早期版本证据

以下记录保留原始版本及其限制；对当时状态的描述不取代上方当前结论。

Cypher 的 Method 元数据现与 C4 共用生成的字段遍历，并验证消费者实际读取的字段。标量属性验证自身字段；签名不读取返回类型；完整／嵌套 Method 结果、属性映射及身份验证完整描述符。泛型属性和声明分区仅在声明类型表存在时要求完整身份，旧表与共享 ID 表遵循同一规则。计数／枚举、graphId、未知属性及无声明表的回答仍不依赖未读取的 ID。此前明确期待 panic 的来源过滤测试现要求类型化完整性错误；这是有意修正损坏输入行为，不是弱化断言。15 项实际 HTTP 用例验证了无部分结果的类型化错误，并保留未消费字段的回答。全部 470 项 Cypher、336 项 Storage 和 188 项 Explore 测试，以及严格 Clippy、格式和生成器检查通过，无失败或忽略测试。独立源码审查通过，最终源码／日志哈希与两份收据一致：`/private/tmp/graphite-cypher-method-integrity-gate/receipt.json` 和 `/private/tmp/graphite-method-http-gate/receipt.json`。不增加证明缓存、全清单准入或性能通过声明。

C4 的输入边界还会验证独立方法清单，包括没有 CallSite 的图。借用式描述符遍历从方法的规范定义生成；存储 API 按普通检查节点相同的旧版语义校验字符串 ID 范围。不增加通用格式集合限制、更严格的文本解码、缓存或无关事实族验证。实际 HTTP 测试先复现了类名、方法名、参数和返回类型 ID 引起的工作线程 panic／普通 500，再验证修复后的类型化完整性错误；未消费的非映射注解值不改变有效响应。全部 336 项 Storage 和 186 项 Explore 测试、严格 Clippy、格式和生成器检查通过，无忽略测试。证据：`/private/tmp/graphite-c4-method-metadata-gate/receipt.json`。注解选择与类来源依赖仍在本次修正之外；这不表示全部元数据完整性或性能验收已完成。

C4 的 CallSite 完整性：带有效 main 到 worker 调用的实际 HTTP 回归夹具，在正常数据上返回 200 application 模型，破坏 CallSite 记录结构后却返回 200 library 模型；非法 caller 字符串 ID 则使工作线程 panic，返回普通 500。修正是在现有请求构建、缓存构建和后台预热路径中，先验证选中的 CallSite 清单再推断。单图及扇出接口保留类型化错误，失败构建不发布推断结果。这与 JVM C4 完整物化 CallSite 的行为一致，无需验证全部无关节点类型。元数据依赖仍需单独审查；本次不宣称 C4 的全部数据完整性或性能验收已经完成。全部 184 项 Explore 测试、严格 Clippy 和格式检查通过；独立源码审查未发现阻碍。测试覆盖失败重试、不发布缓存、构建许可释放、有效新版本恢复，以及预热队列越过损坏图后继续处理正常图。证据：`/private/tmp/graphite-c4-integrity-gate/`。最初测试写错路由，未执行到目标行为便失败；该失败和修正后的复现均保留。

缩减范围后的候选仅移除了 Attempt 070 的 DISTINCT 专用入口。全部 21 项定向测试、466 项 Cypher 测试及严格 Clippy 通过，无失败或忽略测试；完整结果、分页探测、图来源及完整性断言均保留。Attempt 070 的原始提交和工作量削减证据继续保留。这减少了无关交付范围，但不证明性能验收通过：该提示也影响冷路径校验证明的适用条件，累计候选仍需新的代表性多图比较。详见按时间记录的实验日志中的 Attempt 097。

子图接口存在与节点详情相同的未检查读取缺口：对持久化坏记录夹具的实际请求返回了 200 空图，非法字符串 ID 则导致 panic。现已沿遍历链路传播检查读取失败，并复用相同的 HTTP 类型化错误映射。失败后不会返回此前累积的部分节点或边。真正不存在的中心节点、深度限制、遍历顺序及已有数量上限保持原有行为。三项新增 HTTP 测试覆盖损坏的中心节点、实际访问的邻居及深度零之外未访问的邻居。全部 181 项 Explore 测试和严格 Explore Clippy 通过，独立源码审查未发现这项有限改动的缺陷。证据保留在 `/private/tmp/graphite-subgraph-parity-gate/`。这是本地正确性证据，不是托管验证或性能验收。

完整 JAR 的事实清单复核：外层验证程序检查事实族数量为正，但它不是唯一的保留检查。生产事实会话拒绝缺少或超额的已提交记录，并封存其内容；写入器再次核对精确声明数量，随后在发布前读回并验证保存的记录与引用。已完成的完整 JAR 运行经过了这条链路。这证明的是已提交清单的保留，不是独立证明提取器发现了输入中的每项事实。验证程序会删除完整 JAR 的输出载荷，因此保留的产物不支持另一次逐记录审计。不能仅因外层断言弱于生产检查，就新增门禁或要求重跑。

后续本地正确性修复关闭了节点详情 GET 的两端行为缺口：Rust 此前把损坏或不支持的记录返回为 404，非法字符串 ID 还可能导致 panic。该接口现复用已有检查读取器和错误响应：所需数据损坏返回 500 `cypher_integrity_failed`，不支持的数据返回 422 `cypher_unsupported`，真正不存在仍为 404，非法 ID 仍为 400。五项新增 HTTP 测试覆盖这些情况、查找别名及全部 17 种已捕获的旧节点响应。全部 178 项 Explore 测试和严格 Explore Clippy 通过，无忽略测试。复现失败、最终源码与日志哈希保留在 `/private/tmp/graphite-get-node-parity-gate/receipt.json`。这些本地证据不覆盖相邻的边／子图接口，不替代新源码的托管验证，也不关闭尚未通过的性能验收。

同一 096 二进制的完整压力负载采样已完成：1,679 份诊断响应与恢复检查全部通过，采到 1,690 个样本，未报告样本丢失。热点循环已经复用完整域证明。指令样本定位到普通遍历及检查节奏／取消处理，但不能证明其中有可删除的检查，也不能归因额外的 0.38–0.48 秒 CPU。没有据此继续修改暖路径；首次查询成本仍是独立问题。已发布 `1cfac356d` 的全部适用工作流已通过，包括 [benchmark 正确性／OOM 46836655283](https://github.com/johnsonlee/graphite/actions/runs/46836655283)。独立归档核对确认七个 JVM 模块行覆盖率均为 100%，26 项 Windows 原生测试与一项 Darwin 原生测试均无跳过，1,042 项 JVM／Rust 对照检查和 39 项 MCP 检查通过。托管 benchmark 核对覆盖 8,838 份完整查询响应、全部 73 项两端预期值一致性、64 图范围、完整 Tika／Hive／Kotlin 检查，以及每端七份不超过 4 GiB 的退出堆记录。由于 cgroup 创建被拒绝，构建阶段包含子进程的总 CPU 不可得，不能用 fork 进程自身 CPU 替代。这关闭当前产品版本的托管正确性证据缺口，不表示累计性能或全部 P1–P7 义务已完成。[采样证据与限制](cross-graph-cypher-optimization-attempts.md#attempt-096-complete-pressure-mix-attribution)。

已发布的确切版本 `1cfac356d` 完成了相对已接受基线 `a65c8cb6` 的两轮完整 real64 累计比较，顺序为预先声明的 C1/B1/C2/B2。全部 18,396 份完整响应、源码／输入身份、64 图范围、OOM 与恢复检查通过。复用的历史判定函数给出全部 73 项压力 p50 和 73 项尾延迟判定 PASS，没有缺失的独立采样。加载耗时与各阶段 RSS 检查均通过。**累计验收仍失败：**首次查询 CPU 分别为 1.53 → 25.25 秒、1.60 → 24.84 秒；压力 CPU 为 8.40 → 8.88 秒（超过 5%）和 8.32 → 8.70 秒（在 5% 内）。压力阶段耗时分别增加 148.541 和 97.583 毫秒，均未通过严格不增长规则。首次查询的逐用例判定为 25 项 FAIL、46 项 PASS、两项 INDETERMINATE；首次查询阶段耗时也未通过。这关闭了该候选的暖查询 p50/p95 问题，不表示首次查询、压力总成本、构建／保存或最终交付已通过。见 [Attempt 096 结果](cross-graph-cypher-optimization-attempts.md#attempt-096-cumulative-two-cell-results)。

针对未改变的 095 产品代码，独立诊断已测出首次查询的重复工作：67,557,581 次成功语义校验中，48,119,482 次发布时同一物理表的证明已被发布。原始谓词只查询四个 CallSite 字段，但非 CallSite 类型占 48,138,920 次校验。全部 16 份原始 real64 响应及 17 条请求计数记录通过核对。这是插桩工作归因，不是性能改善或可节省 CPU 的估计。Attempt 096 已据此在两端实现固定类型缺失字段修正：完整 framing 可证明不存在的字段，无需解码未使用的值；实际读取的值与 Annotation 动态键仍须校验。实现文档记录了损坏输入的行为变化与正确性证据。上面的两轮累计结果替代此前尚未测量的状态。[详细证据与限制](cross-graph-cypher-optimization-attempts.md#first-use-duplication-and-node-kind-attribution-after-attempt-095)。

本地 `29d3b5f13` 将两份证明位图合为每 32 个物理记录共用一个原子字，保留独立的 framing／语义位和全部 checkpoint。定向测试、全部 969 项受影响模块测试及严格 Clippy 通过。两组原始 real64 诊断的全部 48 份完整响应、身份、输入封存及恢复检查通过，但两个冷路径目标均未改善：首次批次 CPU 从 18.00 增至 18.41 s、延迟约从 4573 增至 4680 ms；冷直方图 CPU 从 7.34 增至 7.44 s、延迟约从 1891 增至 1921 ms。暖路径观察方向相反。首次批次的进程生命周期 RSS 峰值减少 51,916,800 字节，独立冷直方图则增加 999,424 字节；这不是分阶段 RSS，也未证明收益来自位图分配。保留候选作为混合、未接受的中间结果，继续厘清取舍，不据此再追加推测性优化或选择有利重跑。见 [Attempt 095](cross-graph-cypher-optimization-attempts.md#attempt-095--publish-framing-and-semantic-proof-in-one-atomic-word)。不宣称累计验收通过。

中英文 README 已修正 P4／#234 的资源文档缺口：值查询明确要求生产者提供 ResourceValue 节点，JVM 查找示例从 ResourceFile 出发，并明确 RESOURCE_CONTAINS 尚不支持。这是依据 `ResourceInventory`、`ResourceReads`、`ResourceConfigLinkingTest`、Apple 资源输出和共享边目录所作的文档修正；没有增加提取能力，也没有改变查询行为。

已发布 `b80377a47` 的 JVM、Rust、Apple、JavaScript 和 TCK 工作流均已成功完成。2026-12-02 再次核对，[benchmark 正确性与 OOM 工作流](https://github.com/johnsonlee/graphite/actions/runs/46823416361) 也已成功完成。这覆盖该已发布版本，不覆盖后续本地候选；托管环境计时仅作报告。前置依赖与累计验收义务仍未关闭。

本地候选 `0a2c2de2c` 让语义证明满足结构检查，并删除重复的结构证明发布。全部 967 项 Storage／Cypher／Explore 测试、定向别名／取消用例及严格 Clippy 通过。real64 首次批次比较中，冷 CPU 从 19.99 降至 17.77 s，延迟约从 5183 降至 4597 ms。但独立的冷图直接遍历比较中，CPU 从 6.78 升至 8.04 s，延迟约从 1772 升至 2070 ms；暖遍历基本持平。全部 48 份原始预期响应及两组输入／身份／恢复核对通过。保留目标负载收益作为中间候选；冷图直接遍历的增加仍未接受，不能用其他收益抵消。这不是相对 a65 的累计验收。精确样本与限制见[实验记录 Attempt 094](cross-graph-cypher-optimization-attempts.md#attempt-094--reuse-semantic-proof-for-structural-framing) 及两份保留的证据目录。

已发布 `ce96d603b` 的 Rust Linux 任务在产品编译前安装失败：任务 `143257636960` 遭遇 Ubuntu 镜像连接超时，定向重跑 `143259556319` 再次失败。Windows Rust 检查通过。修复将独立且经过签名验证的 APT 来源切换到 Ubuntu 主 archive 与 security HTTPS 端点，保留严格索引刷新、安装失败及静态链接门禁。本地工作流解析和 Bash 语法检查通过；首次本地检查因缺少 PyYAML 未能运行，随后使用已安装的 Ruby YAML 解析器。随后运行 `46823416383` 中的托管任务 `143262461419` 通过 musl 安装并进入 Clippy。这证明修复后的安装在该 runner 上通过；随后 Linux 任务 `143262461419` 与 Windows 任务 `143262460995` 均成功完成，关闭该已发布版本的 Rust 门禁；不覆盖本地 094 候选。

`8807f84d9` 相对已接受基线 a65 的首次完整累计比较已完成。原始 73 项查询 real64 协议产生 9,198 份完整响应；跨版本精确结果及全部八项正确性／范围／OOM／恢复检查通过。每侧完成 73 次首次查询、146 次预热、1,460 次 C4 并发请求及 2,920 次 C1 请求。原始 systemd 单元以 0 退出，原始响应和百分位核对也通过。

| 边界 | a65 → 8807f84d | 结论 |
| --- | --- | --- |
| 加载 CPU | 24.09 → 23.59 s | 在限额内 |
| 首次查询 CPU | 1.50 → 28.29 s（+26.79 s） | 超限 |
| 并发阶段 CPU | 8.09 → 9.26 s（+1.17 s；+14.46%） | 超限 |
| 加载／首次查询／并发阶段 RSS | +0.218% / +3.781% / +3.152% | 各自在 5% 内 |
| 关系直方图 C4 p50／p95 | 59.166 / 103.566 → 60.953 / 116.292 ms | 仍有延迟增加 |
| 遍历计数 C4 p50／p95 | 51.740 / 60.109 → 62.120 / 68.093 ms | 仍有延迟增加 |
| 关系直方图 C1 p50／p95 | 34.299 / 36.478 → 44.143 / 45.635 ms | 仍有延迟增加 |
| 遍历计数 C1 p50／p95 | 33.499 / 34.342 → 44.052 / 48.771 ms | 仍有延迟增加 |

保留此前已验证的暖查询增量，但累计验收仍未通过。092 早先的混合父版本配对及带采样的冷查询记录仍是独立证据，本轮没有消除其因果不确定性。零结果／四属性查询的 C4 p50／p95 为 0.212/2.394 → 34.721/50.107 ms；其 C1 p50 为 0.246 → 0.278 ms。不追逐亚毫秒独立查询的百分比，也不根据这个反差推断竞争原因。启动至首次查询完成为 23,996.900 → 30,254.531 ms。不声称构建／保存性能已通过。精确身份、全部样本和核对结果保留在 `/private/tmp/graphite-092-a65-full-plan/`，附 `completed-evidence-seals.json`。

后续本地内联实验 `8807f84d9` 的证据是混合的。在未改动的 real64 关系直方图 C4 配对中，相对 `32ee6d951`，重复请求延迟从 206.911–208.927 降至 169.590–170.987 ms，CPU 从 0.80 降至 0.66 s；但冷请求延迟从 2407.757–2409.149 升至 3203.810–3204.671 ms，CPU 从 8.85 升至 12.55 s。全部 16 份响应、输入校验及恢复检查通过；生命周期 RSS 增加 3,063,808 字节。保留已验证的暖查询收益作为中间候选，冷请求增加仍未解决、未接受。这不是新的累计性能结论。证据为 `/private/tmp/graphite-neighbor-inline-092-forced-pair/paired-summary.json`。

已发布 `8a69a6ac5` 的 JVM 运行 `46816247171` 已通过，包括三个平台的生产任务及绑定源码／类身份的最终覆盖率合并（`143244587631`，合并检出为 `aa5e3eb8847ca3f5923ac7553df4615d5202fec1`）。七个模块均达到 100%：Core 覆盖 4,378 行；Cypher 6,928；Explore 5,507；IR 239；Query 436；SootUp 6,320；WebGraph 10,807。该版本的 Apple、JavaScript 和 TCK 也已通过；Rust 运行 `46816247149` 随后通过；benchmark 任务 `143238924940` 及发布任务 `143255762881` 随后在运行 `46816246986` 中成功完成。这关闭了已发布版本的托管正确性／OOM 门禁，不代表上文独立性能失败已解决。这些结果不覆盖后续本地内联实验。合并日志摘录为 `/private/tmp/graphite-8a69-ci-jvm-aggregate-excerpt.txt`。

`32ee6d951` 与 a65 的原始完整协议已完成：**9,198 份完整响应**、跨版本精确结果及全部八项正确性／范围／OOM／恢复检查通过。每侧执行 73 次首次查询、146 次预热、1,460 次 C4 并发请求及 2,920 次 C1 请求；全部 73 项查询都符合未改动的 C1 选择规则。验收仍未完成。

| 边界 | a65 → 32ee6d | 结论 |
| --- | --- | --- |
| 首次查询 CPU | 1.56 → 28.08 s | 超限 |
| 并发阶段 CPU | 8.27 → 10.54 s | 超限（+27.45%） |
| 加载／首次查询／并发阶段 RSS | +0.130% / +3.790% / +3.048% | 各自在 5% 内 |
| 关系直方图 C4 p50／p95 | 50.953 / 107.465 → 71.091 / 136.770 ms | 仍有延迟增加 |
| 遍历计数 C4 p50／p95 | 53.757 / 62.627 → 70.182 / 77.637 ms | 仍有延迟增加 |

直方图 C1 p50／p95 为 34.308/35.483 → 53.667/55.364 ms；遍历计数为 33.542/35.028 → 52.999/54.195 ms。四属性零结果查询现已有 C1 证据：0.255/0.302 → 0.352/0.502 ms，对应 C4 为 0.219/3.013 → 40.573/55.409 ms。这些不同测量边界不能直接解释原因；应优先归因仍有实际开销的关系遍历，而不是反复优化独立运行不足一毫秒的查询。加载 CPU 为 24.47 → 23.52 s；注册表就绪为 24,119.355 → 22,659.885 ms，启动至首次查询完成为 24,956.509 → 30,160.206 ms。本次使用已有图的运行不能证明构建性能。证据为 `/private/tmp/graphite-091-a65-full-plan/{audit-summary.json,resource-comparison.json,selected-query-comparison.json,completed-evidence-seals.json,native-evidence.tar.gz}`。

`32ee6d951` 的完整域校验复用通过了受影响的正确性检查，并保留公开 Rust 注册表类型。它与 `964535593` 的 real64 关系直方图 C4 配对通过全部 16 份完整预期响应及恢复检查。重复请求延迟从 892.055–894.844 降至 207.223–209.740 ms，CPU 从 3.55 降至 0.82 s；冷 CPU 从 9.37 降至 7.20 s。生命周期峰值 RSS 减少 7,016,448 字节。保留此增量，但它不证明相对 a65 的累计验收。证据为 `/private/tmp/graphite-endpoint-091-pair/{paired-summary.json,root-audit.json,completed-evidence-seals.json}`。后续完整比较记录在上方；本记录后面的 `6ba50447` 数字仍作为历史证据保留。

Review `7315272537` 的夹具可复现性问题现由 `EndpointFixtureReproductionTest` 和夹具 README 中的生成／打包命令覆盖。测试采用原始 JVM 构造和有意损坏操作；五个变体的全部 85 个组件与未改动的已提交归档逐字节一致。完整 Explore 套件通过 278 项测试，无跳过；提取比较辅助函数修正首次嵌套层数问题后，Detekt 也通过。主代理已核对最终源码／日志哈希及 XML 计数。证据为 `/private/tmp/graphite-endpoint-reproduction-receipt.json`。组件比较不代表已经验证整个归档封装的字节再生。

针对 review `7315272537`，保留的 `zero/global-wide-four-properties` 样本给出以下 p50／p95，单位为毫秒。该查询在全部 64 个图的四个调用点属性中搜索一个不存在的字符串，返回这四个属性并限定 LIMIT 200。

| 候选运行 | a65 C4（20 个样本） | 候选 C4（20 个样本） | a65 C1（40 个样本） | 候选 C1 |
| --- | --- | --- | --- | --- |
| 4716 | 0.204 / 1.110 | 140.997 / 147.245 | 0.176 / 0.202 | 不可用（0 个样本） |
| 6ba | 0.218 / 2.579 | 414.392 / 458.439 | 0.252 / 0.289 | 不可用（0 个样本） |

未改动的协议仅在某一侧自己的 C4 p50 低于 100 ms 时，才将其选入 C1；两轮候选都未入选。主代理已从原始响应记录重新计算以上数值。这表示缺少独立比较，不能证明独立运行已恢复，也不能据此归因延迟。原始文件路径和全部样本保留在 `/private/tmp/graphite-zero-four-properties-c1-audit/`。

Review `7315272537` 提出了两个端点检查疑问。调用链核对确认，反向 Hop 的锚点在进入 `flush` 前，已通过 `matching_refs` 和 `sweep_prepared` 的记录校验。不能假定过程或 UNWIND 返回值自带结构证明：已绑定的独立节点 MATCH 在标签筛选通过后检查记录，关系 MATCH 在消费选定弧时检查两端。标签未匹配、没有弧或零跳路径本身不消费端点结构；显式值访问和返回节点仍分别检查。反向锚点处已补充注释说明上游校验来源。这是对既有行为的源码解释，不是新增运行证据。

该已发布版本的托管 benchmark 运行 `46669322503` 也已成功完成，包括最终门禁任务 `142744696495`。其正确性／OOM 结果不代表正式性能验收。Apple 仍为失败的工作流，两次编译前依赖索引失败保留在下文。

已发布 `6ba50447` 的 Rust 托管运行 `46669322909` 在 Linux 和 Windows 上通过。Linux 的真实夹具阶段执行了 331 项 Storage 和 459 项 Cypher 测试，无失败或忽略项；HTTP 差分检查通过 1,042/1,042 项，MCP 通过 stdio 和 `/mcp` 在三个图上通过 39 项检查。严格 Clippy 及声明类型／可移植事实互操作阶段也通过。Linux 任务 `142719878398` 的原始日志为 `/private/tmp/graphite-6ba50447-ci/rust-linux.log`。这些证据仅覆盖该已发布版本，不覆盖后续本地优化。

`6ba50447` 的端点依赖修正已有以下本地证据。Rust R6 通过了五个 JVM 产出夹具上的 120 项 HTTP 检查、存储层结构／别名检查、全部 459 项 Cypher、173 项 Explore 和 330 项 Storage 测试（无忽略项），以及全 target／全 feature Clippy。日志保留在 `/private/tmp/graphite-rust-endpoint-r6-{focused-storage,focused-http,full,clippy}.log`。JVM R6 通过 1,463 项 Cypher 和 277 项 Explore 测试，行覆盖分别为 6,928/6,928 和 5,507/5,507。WebGraph 通过 609 项测试，另有九项明确的平台跳过；本机覆盖为 10,750/10,807，改动的存储类无漏行，随后 `6ba50447` 的托管运行 `46669322416` 已通过 Linux／macOS／Windows 合并：七个模块均为 100%，WebGraph 为 10,807/10,807。最终合并任务为 `142731516632`（merge checkout `9cf630328cdf60092efa589a72b39279139811c5`）。未改动的 Core 结果为 596 项测试及 4,378/4,378 行；完整 Hive、Kotlin compiler 和 Tika JAR 的正确性／OOM 检查均在 4 GiB 下通过。最终 properties(n) 声明属性回归覆盖相应持久化模式和版本并通过。回执为 `/private/tmp/graphite-edge-jvm-gate/r6/{receipt.json,last/receipt.json}`。这些结果不代表累计性能或最终验收。

此前整条路径匹配后才求值谓词的实验通过了定向检查，却破坏了既有 JVM 重汇路径的工作预算测试。契约审查未发现引入新谓词调度的要求。R6 恢复既有谓词求值和工作计费，同时保留结构性端点引用。失败实验及其静态检查结果保留在 `/private/tmp/graphite-edge-jvm-gate/full-r4c-depth/receipt.json`；该实验的测试结果不是 R6 的证据。

**历史累计比较：** `6ba50447` 与已接受 `a65c8cb6`。8,958 份完整 typed 响应、跨版本精确结果、实际 64 图范围、输入身份、OOM 及已声明错误恢复检查全部通过。协议不变：每侧 73 次首次查询、146 次预热和 1,460 次压力请求；C1 选中基线 73 项、候选 67 项（2,920／2,680 次响应）。每项压力查询有 20 个样本，使用最近秩 p50／p95。未补造缺失比较。

| 边界 | 已接受 a65 → 候选 6ba | 结论 |
| --- | --- | --- |
| 注册表就绪 | 25,314.044 → 24,272.257 ms；CPU 26.46 → 25.06 s | 单次新进程观察，不代表构建验收 |
| 启动至首次查询完成 | 26,012.219 → 31,923.443 ms | 退化 |
| 首次查询 CPU | 1.84 → 29.59 s | 超过上限 |
| 压力阶段 CPU | 8.34 → 70.58 s | 超过上限 |
| 加载／首次查询／压力阶段峰值 RSS | +0.211%／+3.789%／+2.978% | 分别在 5% 内 |
| 关系直方图 C4 p50／p95 | 49.899／107.665 → 893.974／1338.983 ms | 严重退化 |
| 遍历计数 C4 p50／p95 | 55.711／60.766 → 846.448／1355.226 ms | 严重退化 |

端点修正因已验证的语义而保留，但新增查询开销不被接受。对精确候选进行的 real64 预热采样中，1,372 个样本的 723 个（52.70%）归属于新增起点记录头入口／出口的时钟检查；实际 ELF 调用点已核验，无丢失样本。对成功记录头读取采用有界轮询的修正 `964535593` 已通过 964 项 Rust 模块测试、120 项 HTTP 检查、两项定向边界测试及严格 Clippy。其匹配的父版本 real64 C4 配对通过全部 16 份响应：暖延迟从 1804.734–1805.077 降至 892.159–895.598 ms，CPU 从 7.17 降至 3.55 s；冷 CPU 从 19.88 降至 13.55 s。生命周期峰值 RSS 增加 1,200,128 字节。保留此改进，但它不证明相对 a65 的累计 p50／p95 或资源验收。完整父／候选样本保留在 `/private/tmp/graphite-candidate-header-090-pair/`。没有通过有利重跑或修改负载掩盖结果。证据：`/private/tmp/graphite-endpoint-identity-a65-full-plan/{audit-summary.json,resource-comparison.json,completed-evidence-seals.json,native-evidence.tar.gz}`。此前 `4716c1e4` 结果保留在按时间排列的实验记录中。剩余托管 CI、独立构建／保存验收及仍未合并的 #239 前置依赖继续分别跟进。Apple 运行 `46669322388` 两次均在严格获取 Ubuntu 依赖索引时失败，未进入 Linux 产品编译或测试；第二次普通 archive 已可用，但 security 索引仍失败。两次原始日志保留在 `/private/tmp/graphite-6ba50447-ci/`，不能据此认定产品通过，也未放宽签名或包依赖要求。

## Attempts 064–070 的范围复核

不能把这些改动整体描述为 schema 的必要要求。源码复核区分了它们的实际作用：

| 尝试 | 当前行为 | 与本 PR 的关系 |
| --- | --- | --- |
| 064 | `partition.rs` 在源顺序已证明首个代表最早时保留它。 | 通用关系查询优化；逻辑 schema 不要求它。 |
| 065 | `scan.rs` 和 `pipeline.rs` 对符合条件的紧凑投影使用有界前缀。 | 通用的过量读取削减，不是 schema 契约。 |
| 070 | 交付候选移除了 DISTINCT 专用入口；共享的紧凑投影支持及语义回归测试保留。 | 历史候选 `950c0fd21` 保留。不否认其工作量削减，但它独立于 schema 要求。缩减后候选的累计性能尚未得到证明。 |
| 066、068 | `fastpath/bounded_groups.rs` 归并有序源分组，并以一次堆修复推进。 | 通用聚合优化。068 依赖 066 引入的归并；两者都不定义 schema 语义。 |
| 067 | `Graph::validated_ordered_call_site_reusing_positive`在进行中的扫描里复用已完成的同属性证明。 | 避免重复校验，是性能实现选择，不是逻辑模型要求。 |
| 069 | `source/directory.rs` 对已捕获文件代的读取使用缓冲。 | 直接涉及本 PR 引入的保留文件代 I/O；缓冲大小仍属实现选择。 |

交付决定：保留现有 064–069 实现并冻结范围，仅移除 070 的独立 DISTINCT 入口。这关闭的是范围分类，不是性能验收。064 避免重复比较代表项，并保留显式排序回退；065 已参与校验准备和有界消费。066／068 的有序归并作为一组保留：累计运行记录了分组和压力 CPU 改善，但不能分别归因到这两项增量。067 直接复用已发布的同属性完整性证明；069 为本 PR 引入的文件代捕获 I/O 提供缓冲。移除这些保留路径会引入额外依赖变化，却没有已证明的正确性或资源收益。既有回归测试、回退路径、提交和测量继续保留。这是有限的实现选择，不是新增 schema 要求，也不授权继续扩展通用查询优化。无需新建 PR。

冷路径复核也排除了直接删除 `traversal_kind` 末尾控制检查的做法。`check_framing` 可能观察到并发发布的证明而直接返回，自身并未执行该检查；其发布前检查还服务于引用校验。当前实现区分成功发布与冷路径调用者的成功退出，删除任一检查都会改变控制行为。安全的重新设计必须覆盖这两条路径，不能仅因源码相邻就将它们视为重复工作。

## 历史状态：43a2887b 及其当时待验证的后续版本

**验收尚未完成。** 当前已发布产品为 `43a2887b`；`aed9737e` 是本地清理，不是新发布或已全面验收的候选。已发布的 Rust 纯节点查询准入验证实际访问的依赖，不再扫描整个声明节点域；该发布版本的关系查询准入尚未改变。独立 integrity 计数器、请求参数及专属预算错误已删除；取消/截止时间检查及既有查询工作预算语义保留。本地关系改动 `32874d3a` 通过 449 项 Cypher、172 项 Explore 测试及两个包的 Clippy，尚未发布或通过性能验收。未提交的 JVM 候选仍在修正。

| 要求 | 当前证据与剩余工作 |
| --- | --- |
| Rust 查询/存储正确性 | 本地日志记录 Cypher 454 项、Explore 172 项、storage 304 项通过，查询依赖闭包的 Clippy 通过。这些组件结果不证明 hosted 整体验收或后续未提交改动的正确性。 |
| JVM 预算删除 | 封存的删除快照通过 39 项测试，无失败或跳过，Cypher/Explore Detekt 通过。其 receipt 明确保留 JVM 全域准入，不包含完整模块覆盖率及性能验收。 |
| Windows 发布与身份 | `43a2887b` 的八项 Windows 用例实际执行且通过，无跳过：一项同源保存、四项索引输出、三项身份检查。这是已测范围，不代表所有已有目录替换工作流均受支持。 |
| ABI 与保全 | `76c82e3f` 已证明所测冻结旧客户端的链接/默认方法行为及读取器复制回退。已编译的委托包装器不会自动转发编译时不存在的能力。这不证明任意第三方包装器或代表性多图性能。 |
| Hosted CI | `43a2887b` 的 Rust 运行因格式检查失败；`aed9737e` 包含本地修正。Apple 已通过，本次更新时 JVM 仍在运行。Benchmark 运行 `46553972822` 因 Maven Central 下载 JNA 5.17.0 返回 HTTP 429 而准备失败：候选 JMH 包未生成，候选测量不可用。已完成的基线不能证明候选通过或发生退化。 |
| 首次导入的生产者保全 | `0cd315d0` 对照首次原生导入前的 Web 当前六个事实族及其全部记录。`e25810c1` 在保存前捕获真实 DEX 和小型 classfile 夹具提交的全部定义／计数／记录，三项 JVM 定向测试及 Detekt 通过。`587c0c89` 加入 Apple CI 交接检查；本地用实际 `43a2887b` AcmeApp IR 及其 hosted JVM 包首次导入，保留了 13 个事实族和 210 条记录。这些是直接的夹具级保全检查，不是完整语料或性能验收。 |
| 覆盖率、资源与性能 | 累计覆盖率及正式匹配多图性能/资源验收仍未闭合。历史正确性运行通过及已保留优化不能消除已记录的 CPU/RSS 与延迟回归。 |

证据：`/private/tmp/graphite-query-scope-full-third.log`、`/private/tmp/graphite-query-scope-storage-explore-full.log`、`/private/tmp/graphite-43a-windows-evidence/verified-results.json`、`/private/tmp/graphite-jvm-budget-removal-passed/receipt.json`。此前失败运行继续保留。源码审查本身不是执行证据。生产者记录：`/private/tmp/graphite-web-producer-inventory-passed.json`、`/private/tmp/graphite-jvm-producer-inventory-passed/receipt.json`、`/private/tmp/graphite-43a-apple-handoff/inventory-receipt.json`。Apple 历史检查器调用最初未通过既有当前夹具断言；随后仅比较历史库存，以及独立的当前 AcmeApp 导入检查均通过。

## 历史状态：0f4937bf 及当时待验证的后继版本

以下状态记录早于 `43a2887b`。其中待办说明与表格描述所列历史版本，不代表当前已发布产品。

**验收尚未完成。** 下一候选包含 JVM 存储改动 `cbec2af1`、Rust 目录捕获改动 `05144a4d` 及前置发布恢复改动 `5a70adb7`，这些改动的首次 hosted 编译与测试尚待执行。 已发布的 `0f4937bf` 与 `d33f6c7f` 配对，通过了 hosted 正确性及 OOM 门禁。基线服务进程首用 CPU 为 3.28 秒，候选为 56.37 秒。正式性能及资源验收仍待完成。按声明域准入的策略仍需对照 P5 的必要记录契约审查。

| 要求 | 最新证据及待完成工作 |
| --- | --- |
| Legacy 查询语义与兼容性 | 已有损坏记录复现必须保持修复。无关损坏记录是否应阻断带过滤或 LIMIT 的查询尚未确定；已合并模型不要求按整个声明域准入。 |
| 原生正确性与可用性 | Attempt076/077 每臂均完成 73 条首用、146 条预热、1,460 条 C4 压力及 2,920 条隔离请求。73 条类型化结果和 3,557 项封存检查全部匹配。独立恢复探针通过，但不能证明饱和负载或确定性超时行为。 |
| 下游 CI | `0f4937bf` 的 Rust 真实 fixture 阶段通过 275 项 storage 和 441 项 Cypher 测试，此前跳过的七项类型 fixture 用例均已执行。JVM 七个模块的行覆盖率均为 100%，三个整包 JAR 检查全部通过。hosted 基准通过七项前端和八项原生检查。 |
| 原生资源及查询延迟 | Attempt077 首用 CPU：1.50→32.59 秒；首用 RSS：5,134,708,736→5,486,104,576 字节（+6.84%）；wrapped-DISTINCT C4 p95：6.791→43.993 毫秒。保留的改善不代表累计恢复；这些仅为 report-only 观测。 |
| JVM 构建/保存 | 历史 real64 CPU 和 RSS 超出各自的 5% 限制。修正后的 hosted 采集器记录了两臂 JVM fork 自身的 CPU 和进程峰值 RSS。运行器拒绝创建 cgroup，因此缺少构建总 CPU；正式配对验证仍待完成。 |
| 前置正确性 | `d33f6c7f` 的 JVM 和基准工作流通过，Rust 发布恢复测试失败。同一测试在 `0f4937bf` 通过。下文保留了前置版本的失败记录。 |
| 重新核对的存储与准入 review | 候选已实现委托图保存和读取器的可移植代次捕获。单名额 facts 准入改动已通过本地独立混合 HTTP 检查，其 hosted 验证仍待执行。 |

实现仍集中在 [#238](https://github.com/johnsonlee/graphite/pull/238)，唯一前置为 [#239](https://github.com/johnsonlee/graphite/pull/239)。#237 和 #240 已关闭并合并到 #239。以下按时间记录证据：各项发现与成功结果仅适用于所列快照，不自动适用于当前候选。

## 历史未闭合存储 review：0f4937bf

下表保留历史产品版本 `0f4937bf` 上的发现，不是 `43a2887b` 当前未修复缺陷的清单。其后继候选的 `cbec2af1` 加入委托图保存，并在无法建立硬链接时复制并核验读取器快照。旧代验证改在输出文件系统进行，仍会复制旧图。异常退出后的清理仅覆盖 Linux 和 macOS 本地文件系统中带标记的租约。Windows 已有目录替换仍待解决。该快照当时尚待二进制兼容性检查；如今 `76c82e3f` 已证明上文所列旧客户端的实测范围。代表性多图性能验证仍待完成。

Windows 改动 `36b7efdb` 为同源事实保留保存持有来源目录句柄。独立 Windows CI 必须实际执行身份与保存用例，不能跳过。这不实现已有目录的替换发布。

Rust 改动 `05144a4d` 在部分查询捕获中保留组件读取错误，计算指纹和复制仍执行严格检查。其五项目录捕获回归测试已在 hosted `d176a71e` Linux 运行中通过。前置改动 `5a70adb7` 在发布恢复操作结束时释放锁；相应恢复检查已在前置版本及 `d176a71e` 中通过。原始失败及因果归因的限制仍保留在下文。

| 路径 | 剩余问题与数据保留约束 |
| --- | --- |
| JVM 委托图保存 | facts、资源及 fold report 的保留依赖原始对象。候选必须保留透明视图，拒绝不兼容变换，并保持已有编译产物可用。 |
| JVM 读取租约 | 可写挂载仍要求可写租约位置及硬链接。进程异常退出可能留下租约，继续占用旧文件空间。回退必须保留同一来源代次；清理前必须证明目录所有权及不再被使用，不能直接删除。 |
| 替换前验证 | 替换非空图前会将旧图复制到 `java.io.tmpdir` 再验证。即使目标盘有空间，较小的系统临时文件系统也可能失败。仅移动复制位置不能消除构建/保存成本。 |
| 已有输出兼容性 | 基线 JVM 公共 API 和 CLI 支持保存到调用者预建的空目录，并在原路径重新保存有效图；已有 EAGER/MAPPED 回归测试没有操作系统排除条件。尚无证据证明该基线测试曾在 Windows 执行，但新增的已有目录一律拒绝属于兼容性缺口。原生归档发布是另一条工作流，不能证明 JVM 目录兼容性。拒绝无关条目或无效旧图用于保护用户数据；历史直接写入不构成删除这些条目的授权。 |
| Rust 目录查询 | 无关条目错误可能阻断有效图加载。部分查询捕获必须保留必需组件错误，并拒绝完整指纹及复制声明。非法保留事实条目不能被当成不存在的清单。 |

[原始 review](https://github.com/johnsonlee/graphite/pull/238#issuecomment-7266460409) 与当时所审快照的实现分别对应这些历史路径。后续修复及其证据边界另行记录，不能把该表作为当前完成情况的结论。

## 冻结候选：7842236d

产品提交：`7842236dff307e0d4205922e4e8991cd2c50d8e7`。

| 检查 | 实际结果 | 边界 |
| --- | --- | --- |
| Rust workspace | 1,172 项通过，零失败，一项容量测试显式忽略 | 依赖可选外部 JVM 样本的测试提前成功返回不能证明互操作；实际样本消费单独检查。 |
| Rust 格式及全目标 Clippy | 通过 | 仅针对冻结源码。 |
| 生产服务容量正确性 smoke | 使用冻结二进制和 JVM 生成图，显式执行被忽略的测试并通过 | 重复注册用于验证准入与恢复，不是代表性性能证据。 |
| 七个 JVM 模块的普通及专门测试任务 | 3,657 项通过，零跳过/失败/错误；七项 Detekt 全通过 | 不包含 real64 或完整语料验收。 |
| JVM 覆盖率门禁 | **失败** | 必需的 100% 阈值保持不变。缺失覆盖行：core 38、IR 5、query 1、SootUp 6、webgraph 24。Cypher 和 Explore 达到 100%。 |
| Web / Swift / native CLI | 74 / 90 / 6 项通过 | Swift 包含真实 Signal bundle。`/tmp` 与 `/private/tmp` 的路径断言在基线和候选均失败；无路径别名时，候选完整套件通过。原始失败记录保留。 |
| 前端生产者/消费者交接 | 120 条生产 CLI 命令通过 | Web 和 Apple 的基线/候选生产器及读取器保留公开查询响应；候选事实行与覆盖声明在归档和目录间一致。 |
| 通用 JVM/Rust 互操作 | 原生生产样本、JVM 消费及写入、原生重读，以及真实 SootUp 扩展消费均通过 | 包括精确快照依赖及独立声明清单。其他 declared-type 样本检查仍单独跟踪。 |

本地证据位置：

- Rust workspace、Clippy、容量日志：`/private/tmp/graphite-7842236d-{rust-workspace,clippy,capacity}.log`。
- JVM：`/private/tmp/graphite-7842236d-jvm.Lb0d2DVW/{tests,coverage,missed-lines,fixture-seals}.json`。样本封印清单 SHA-256 为 `dcb828a8aad792fe5d1fe1cc7cf8fa56e87ae8b9fb33e73b596d2e3c42be87ed`。
- 前端：`/private/tmp/graphite-schema-frontends-7842236d.mv4EuWKP/evidence.json`，SHA-256 为 `471c6cdae1e5afca5512978380319dc26d5ff12cbf4c97364e16a113a8349adb`。

## 尚未完成的功能要求

对冻结源码的独立检查找到了以下缺口。上述组件检查通过不能豁免它们。

1. 冻结的 HTTP/MCP 事实 API 无法沿通用 `NodeRef` 取得旧 CallSite。只支持 RecordRef 的关联不足以满足常规框架扩展示例。
2. 数据集级运行列表没有把具体观察、批次或结论与其支持执行及独立依据关联起来。覆盖尚无通用可执行关系来处理宽域完整与窄域部分覆盖的例外。
3. 内置投影已有生成映射，但公开投影的身份、版本、依赖及所需操作仍需可发现的契约和显式支持检查。
4. 历史无事实目录的图加载后再次保存，会丢失已有的 `graph.folds.json`；全新目标与同目录保存均复现。新构建仍必须避免继承过期报告。
5. 旧资源、分支定义、声明类型及完整性投影已有保真测试；剩余手写结构映射还需满足 D1 的生成专用实现要求。

冻结提交之后的修复需要单独证据。正在进行的 NodeRef 和来源关联工作不能被描述为已由此候选验证。必需的覆盖率检查、完整 73 条查询的 real64 对照、完整 JAR 正确性/OOM 检查、匹配的多图资源/性能验收，以及可信生产事实 benchmark 适配器仍待完成。本记录不声称性能恢复或整体完成。


## 后续实现证据（工作区）

以下结果只适用于列明的组件验证，不代表新的完整产品冻结候选。问题 1 和 4 已分别在 `512ee00e`、`df30667a` 修复。资格存储、Rust/Kotlin 共享求值、HTTP/MCP 证据与覆盖查询、公开投影发现与执行，以及 native/Web/Apple/JVM 生产归属均已有生产路径验证。新的累计覆盖率和性能门禁仍未完成。

- Native CLI：把原始 dSYM 切片观测与比较后得到的匹配状态分离后，六项 ELF/Mach-O/IPA/dSYM 测试通过。匹配和不匹配结果均标识实际参与比较的镜像清单。日志：`/private/tmp/graphite-native-debug-derivation.log`。
- Apple：运行 91 项测试，零失败，一项依赖环境的 Signal 测试跳过；随后该测试使用真实 bundle 单独通过。日志：`/private/tmp/graphite-apple-qualified-{full,signal}.log`。
- Apple 跨读取器：Swift 输出的 v3 IR 通过 JVM 生产导入、映射重存、原生归档创建及 HTTP 资格查询，保留七个事实族、三条事实、十八个资格项和七条覆盖声明。原提取运行仍在索引零；追加的导入运行不会获得源事实归属。缺少匹配语法仍为部分覆盖。主代理独立重算三个封印产物的哈希并检查三条源事实的证据响应。证据：`/private/tmp/graphite-kover-jvm.mTQUNxps/v3/apple/{sha256,evidence.json}`。

独立审查复现了两项投影问题。已持久化计划中的类型化引用现已进行授权及存在性校验，回归测试重新打开此前被接受的坏快照，并确认零行限制查询也会被拒绝。跨格式公共投影现使用每快照显式绑定适用性；混合 profile 的 HTTP/MCP 测试返回正确记录，未知适用性和缺失声明不会静默变成空结果。共享 Rust/Kotlin 契约已提交为 `1b050000`。累计 Rust 集成检查通过 1,212 项，零失败，一项容量测试保持显式忽略；这是工作区诊断证据，不是冻结后的完整产品验收。剩余 sidecar 生成、累计 JVM 覆盖率、完整 real64/whole-JAR 正确性及匹配的多图性能和资源门禁仍须完成。


## 冻结的集成候选：db7a512a

提交 `db7a512a5e2e2e75a90878ecdd4c3f49b4045544` 包含资格存储、传输及生产器/API 链路。此前的 `fcdd8774` 将剩余 23 个 sidecar 绑定改为生成定义及专用布局；旧 JVM 归档导出的全部 56 个定义和 470 条记录逐字节一致。

冻结 Rust 工作区通过 1,213 项测试，零失败；显式忽略的生产容量测试随后使用新生成的 JVM 图单独通过。四并发请求完成、恢复及无效请求检查仅为正确性证据（`performanceEvidence:false`）。第一次容量检查使用了错误的二进制路径，在启动服务前失败，原失败已保留。格式、生成器一致性及全目标工作区 Clippy 均通过。日志为 `/private/tmp/graphite-db7a512a-{workspace,fmt,generator,clippy,capacity,capacity-verified}.log`。

独立 JVM checkout 运行 3,694 项测试，零失败、零跳过，所有模块的 Detekt、shadow JAR 及 JMH 编译检查通过。初次 Kover 仍遗漏 core 39 行、IR 5 行及 webgraph 26 行。仅修改测试的提交 `ded52272`、`d3eebddb`、`faaae099` 随后使这些模块达到 100%。资源修复 `7778ee33` 修改生产代码后，重新全量运行 webgraph，513 项测试全部通过，无失败或跳过，9,616 行全部覆盖，Kover、Detekt 及 JMH 打包检查通过。七模块覆盖率报告均为 100%，其中六个未变化的模块复用已有证据。原始证据位于 `/private/tmp/graphite-db7a512a-jvm.s3CrLnGX/` 及 `/private/tmp/graphite-7778ee33-webgraph.LEmBPyCv/`。覆盖率不能替代完整语料或性能验收。

审计发现 Web SDK 公共事实边界仍把第三方生产者限制在四个内建事实族。`f04b091c` 将开放 wire 类型与内建生产器类型分离。严格 TypeScript 编译及实际 CLI 交换现可保全第三方事实族、宽整数、NaN 位模式、不透明语法及 list-tree 值；全部 75 项 Web 测试和 CLI 集成通过。

`7778ee33` 修复另一项 P5 保全缺陷：此前保存资源不可用的旧图时会创建空资源组件，将可用性未知改成组件存在但内容为空。Eager 和 mapped 重开、重存检查现保留缺失状态，涵盖同目录及新目录保存；新建空图仍发布已知为空的组件。实际原生 `StoredComponent` 查询确认重存后仍为 `present:false`、`attached:false`。修复前后的证据位于 `/private/tmp/graphite-db7-audit.tMyGNcC/`。

真实 JVM fixture 交接也通过全部 685 项 Rust storage/Cypher 消费端测试，零失败、零忽略；消费前已按生产端清单核对全部 442 个 fixture 文件。这验证的是 JVM 到 Rust 的边界，没有用 Rust 生成的 fixture 替代。日志为 `/private/tmp/graphite-db7a512a-real-jvm-consumers.log`。

`d0a2d611` 修复另一项资源保全损失：通过旧的按路径查询 map 重建已保存资源组件，会丢弃重复路径和非文本条目。重存现复制已固定的组件，并在发布前按生成布局验证，保留原始字节及缺失状态。已释放快照不能被成功保存为空。最终 webgraph 验证通过 516 项测试，无失败或跳过，9,644 行全部覆盖；Detekt、JMH 打包及生成一致性检查也通过。原生查询确认原图、EAGER/MAPPED 副本及其归档中的资源记录、出现身份、顺序和内容精确一致，各输出仍保留自己的图标签。证据位于 `/private/tmp/graphite-final-audit.FQgHhTGm/final/` 和 `after/`。

在 `7778ee33` 上，独立公共 API 驱动已在 4 GiB 堆限制下完成三个完整 JAR，均有正常退出凭据。源图及 mapped 重读匹配已有 golden，原生调用查询也返回相同计数：

| 完整输入 | 节点 | 持久边 | 方法 | 调用 |
| --- | ---: | ---: | ---: | ---: |
| Tika 2.9.2 | 3,900,545 | 4,353,588 | 317,985 | 1,006,172 |
| Hive 4.0.0 | 5,992,153 | 6,376,682 | 452,507 | 1,443,886 |
| Kotlin compiler 2.0.21 | 3,291,664 | 3,785,858 | 264,628 | 922,876 |

输入、产品和驱动身份、显式分析选项及原始结果位于 `/private/tmp/graphite-whole-correctness.W1FtgmnP/`，包括 `protocol.json`、`whole-results.json` 和 `evidence.sha256`。这些是本地生产 API 正确性检查，不是必需的可信 JMH 门禁、Linux 宿主 OOM 证据或性能测量。

`0aecbf9d` 修复一项 D4 生产器缺陷：Web 默认参数及有效实参求值此前被标为直接提取，但修改导入的实现会改变结果，而调用方语法没有变化。调用语法保留直接证据；求值现关联 `CallArgumentModel/1` 和共享的输入清单/运行依据。这描述整次模型运行，不是每一步数据流因果关系。独立 checkout 的全部 76 项 Web 测试通过，实际原生归档/HTTP 检查区分了两种依据，并重算输入清单摘要。显式 v2 输出与 `7778ee33` 逐字节一致。证据位于 `/private/tmp/graphite-web-call-qualification.vNluguRw/`。

`dd1fc758` 修复一项 D1/D5 跨引擎差异：原生 Cypher 将分支比较运算符显示为 `Gt`，而非共享名称 `GT`，关系字符串还丢弃了比较条件。原生输出现保留运算符与实际比较操作数节点。JVM 生成的 fixture 包含全部五类关系及有、无比较条件的分支，两端 JSON、CSV、文本输出逐字节一致。全部 474 项 Cypher 测试及新增 CLI 回归通过，集成后的 root 也重新通过 CLI 检查。证据位于 `/private/tmp/graphite-d1-audit.tLpHouJR/` 及 `/private/tmp/graphite-edge-comparison-root.log`。

`574031fb` 修复 Apple 的 D2/D3 源码/索引对应缺陷。V3 将索引调用与当前的 `ParsedCallSyntax` 记录分开，后者携带实际解析输入的 SHA-256。仅按位置建立的关联是显式推导候选，不能证明编译输入一致；编译来源的显式实参覆盖保持 partial。现有 Cypher 行为及显式 v2 输出保留。将同一真实编译器索引配合两个源码版本，经过 JVM 导入、原生归档导出及 HTTP 证据查询后，索引观察相同、语法摘要/实参不同，且不再错误声称完整覆盖。普通路径 checkout 使用 Swift 6.1.3 和真实 Signal bundle，通过全部 93 项 Apple 测试。原始证据位于 `/private/tmp/graphite-d23-audit.3av0pQGU/`，其中 `stable-path` 指向完整测试日志。Linux 的源码哈希功能现需要 OpenSSL 开发头文件。候选 `c46c864b` 随后使用 Swift 6.1.3、系统 OpenSSL、JDK 17 及在 Linux 构建的 Rust release CLI，通过完整 Linux arm64 链路。Swift 套件共运行 93 项：92 项通过，仅跳过需要 macOS 的 Swift/Objective-C 互操作用例；旧索引、v2 及真实 Signal 资源用例均执行。AcmeShop 生产索引、JVM 导入、目录/归档保全、验证及 HTTP 直接/派生依据与 partial 覆盖检查通过。首次 Gradle 尝试使用源码归档，因发布插件要求 Git 元数据而失败，原日志已保留；改用确切的干净 Git checkout 后成功。证据位于 `/private/tmp/graphite-apple-ci.u8fvS4FR/`。专用虚拟机已在验证后停止。这不能替代托管 Linux amd64 的执行证据。

本地 real64 准备已完成全部 64 张图，包括来源身份、mapped 检查、事实 payload 摘要及资格校验。首次原生回放使用 debug 二进制，在加载 61 张图后超过 300 秒就绪期限，没有发送查询。这次失败单独保留，不能据此判定相对于 release 历史基线的回归。来自同一 `f1532a7f` 源码的 release 构建随后在原期限内注册全部 64 张图，并以四并发完成 73 个查询用例。每个请求均查询全部 64 张图，返回 HTTP 200，完整响应与封存的 `a65c8cb6` 基线一致，包括值、行序及图归属，没有错误或跳过用例。这批新生成的图包含 19,438,099 个节点及 64 个单独核对的生产输入/资格 scope。集成 checkout 独立核验了最终证据清单中的全部 398 个文件。证据位于 `/private/tmp/graphite-real64-oracle.KXwqducg/`，主要结果为 `full/result.json` 和 `full/evidence-final.sha256`。这证明了所声明的本地正确性回放，不是 Linux 执行或延迟/资源验收。

同一批 real64 图还通过未计时的 `/api/facts` 检查。库存返回 64 个独立 scope，与已持久化目录和快照摘要完全一致。单行选择仍匹配全部 64 张图；随后两页各 32 行，按请求顺序返回全部 `ResolutionContext`，没有重复或遗漏。沿引用返回的 64 个 `ResolutionInput` 与独立解码的源记录逐项一致，包括 scope、输入位置和分片摘要。每个响应保留正确的基础绑定与 generation。证据位于 `/private/tmp/graphite-final-gate.HeHCoWbW/`。这些检查不证明持续负载延迟、真实 64 图负载下的取消或 CPU/RSS 验收。旧基线没有通用事实端点，不能为该端点虚构相对性能恢复百分比。

生产事实 benchmark 适配器已独立为 [draft PR #237](https://github.com/johnsonlee/graphite/pull/237)，须独立审核并进入可信目标分支后才能做正式比较。目前未声称代表性多图性能/资源验收通过或整体完成。

## 8aada3a8 的托管验证

[JVM](https://github.com/johnsonlee/graphite/actions/runs/46263379313)、[Cypher TCK](https://github.com/johnsonlee/graphite/actions/runs/46263379540) 和 [Apple](https://github.com/johnsonlee/graphite/actions/runs/46263379182) 工作流已通过。Apple 包含 Linux amd64、macOS 以及 Xcode 到 Linux 的交接，补充了此前本地 Linux arm64 的证据。

[Web 工作流](https://github.com/johnsonlee/graphite/actions/runs/46263379255) 失败，是因为参考生产器使用包版本 `2.5.0`，而安装的发行版使用 `0.0.0-ci.1`；来源信息正确区分了二者。修复 `7ef86d6a` 将参考生产器暂存为发行版本并检查两个可执行程序的版本，保留精确归档比较。本地安装前端检查已通过，仍须执行修复后的托管验证。[Rust 工作流](https://github.com/johnsonlee/graphite/actions/runs/46263379196) 的 Rust 测试通过，但下载 JVM 的 JNA 依赖时因 HTTP 429 失败；该轮不能证明后续 JVM/Rust 互操作门禁通过。

分阶段 CPU/RSS 计量已独立为 [draft PR #239](https://github.com/johnsonlee/graphite/pull/239)，基于 #237。本地 Linux/macOS 控制器测试、Clippy、JMH 打包及独享/共享/不可用 cgroup 检查均通过。独立审查未发现最后增量中的阻断问题，包含八个文件的增量证据清单也已独立重算摘要。这些检查证明计量行为，不是图性能证据。两项测试框架修改均须经过独立审核并进入可信目标分支后，才能用于正式配对验收。

[首次托管 benchmark](https://github.com/johnsonlee/graphite/actions/runs/46263379228) 随后通过兼容性和 OOM 门禁。其准备记录确认可信测试框架为 `a65c8cb6`，使用旧写入路径，因此不能关闭生产事实构建/保存验收。报告和原始证据保留在 `/private/tmp/graphite-pr238-initial-benchmark-{report,evidence}/`。对封存的完整响应回执及响应体摘要进行独立检查，覆盖每个产品 146 个 warmup、1,460 个 pressure 和 2,760 个 isolated 响应。原生服务 cgroup OOM 计数没有增加。计时仍仅供报告；该轮不能证明分阶段资源或性能验收通过。

## 后续要求审计

`8cb7fb83` 消除 D1 中剩余的一处结构重复：JVM 和 Rust Cypher 的关系属性读取与内联匹配现使用共享边目录生成的绑定，保留原有标量属性、不支持属性的行为，以及与完整关系比较值渲染的区别。JVM Cypher 检查/覆盖率及 Detekt 门禁通过；全部 474 项 Rust Cypher 测试串行重跑通过，保存图 CLI 回归也通过。首次并行运行遇到既有临时目录冲突，保留在 `/private/tmp/graphite-relbinding-rust.log`，成功重跑记录在 `/private/tmp/graphite-relbinding-rust-retry.log`。集成 checkout 独立通过生成一致性检查及 Rust 1.100.1 的 Cypher 全目标 Clippy（`/private/tmp/graphite-8cb7fb83-clippy-retry.log`）。这些是正确性检查，不是性能证据。

同轮审计发现尚未满足的要求：JVM 嵌套输入的父容器/成员归属及摘要域、Apple 编译单元/记录归属，以及覆盖接口对历史方法体完整性的限定解释。一个包含 `classes.jar` 的真实 AAR 构建成功却产生零声明，因此 CLI 输入路由测试不能证明 AAR 支持。这些问题需要实现和生产路径证据才能关闭；此前通过的检查未覆盖它们。

`9e2f1035` 和 `4d13628b` 随后实现了限定范围的 GCP1 coverage 规则。JVM 实际写出的证据经 HTTP/MCP 区分五个返回类型不同的重载，客户端可以读取其引用的组件、选项和范围。缺失证据保持 unknown；错误引用、损坏、超时和被中断的扫描不能发布完整结果。Rust Explore 164 项、Storage 211 项测试，以及全部 517 项 JVM webgraph 测试、Kover 和 Detekt 均通过。限定模块检查排除了未修改的大语料任务，整包验收仍单独跟踪。集成 checkout 通过 Rust 1.100.1 Clippy。共用 GCP1 payload 解压后为 420 字节，SHA-256 为 `d31a25946083a99d4a523695ce03e37c62b1341d67c51908b32e400f355ab74f`。日志：`/private/tmp/graphite-recorded-body-webgraph-focused.log` 及 `/private/tmp/graphite-d4-integrated-clippy.log`。

`b06e90ce` 随后保留 Apple 编译单元依赖及归属于原始记录的观察。实际保存的事实保留三个单元、两个目标三元组对同一个原生记录的引用，声明和调用引用与该记录一致。另一个编译器测试保留同一文件/模块在不同条件编译下的不同记录。macOS 上全部 94 项 Swift 测试通过，包括真实 Signal bundle 和 Objective-C 缺失 owner 的覆盖判断。相同输入的新旧图有 18 个既有物理组件逐字节一致，显式 v2 输出也保持不变。证据位于 `/private/tmp/graphite-apple-units.pYJMIO8P/`，完整测试日志为 `/Users/johnsonlee/.codex/benchmarks/apple-validation/schema-compiler-units.rB78yE0v/full.log`。此新增量的 Linux 执行仍待完成。

`029203cc` 和 `bcb91114` 实现 JVM 内容域、成员归属及 AAR 字节码加载。实际保存图区分共享内容的不同成员；反转 classpath 顺序后，选中的类来源及其唯一一条调用一起改变。独立审查复现并验证了重复方法体输出、同名 ZIP 歧义及临时资源泄漏的修复。最终候选通过 core 584 项、SootUp 824 项、query 62 项测试，没有失败或跳过；覆盖率分别为 4,258/4,258、6,303/6,303、436/436。Detekt 和 shadow JAR 构建通过。另行执行的 AAR 构建由此前冻结的原生读取器重开，保留有类型的来源、内容和声明，且未遗留归档临时目录。原始调用重数失败及 AAR 空图记录仍保留在 `/private/tmp/graphite-jvm-d3.Rm8lu45u/`，最终证据为其中的 `f34a7fe6-evidence/` 和 `f34a7fe6.log`。这些改动仍须接受累计托管验证及代表性负载验收。

`f48c3873` 修复 APK 平台声明缺失：读取实际胜出的平台类来源，并校验类文件内部名称。对保存事实的独立比较确认，原有 82 个 DEX 类、270 个方法及其来源与重数全部保留；新增恰好两个平台类、四个方法，均记录 classfile 格式及平台来源。既有调用查询结果不变。覆盖结论描述本次选中的解析视图，不代表整个 SDK。SootUp 的 824 项测试和 query 的 62 项测试通过且无跳过，行覆盖率分别为 6,320/6,320 和 436/436；Detekt 与生产 shadow JAR 构建通过。源码相同的提交 `f92e65a4` 的证据保存在 `/private/tmp/graphite-platform-headers.zvW2ue1v/`。这一增量的累计托管验证仍待完成。

## 854ac069 的托管验证

累计 [JVM 工作流](https://github.com/johnsonlee/graphite/actions/runs/46267792296)、[Apple 工作流](https://github.com/johnsonlee/graphite/actions/runs/46267792393)、[Web 工作流](https://github.com/johnsonlee/graphite/actions/runs/46267792416) 与 [Cypher TCK](https://github.com/johnsonlee/graphite/actions/runs/46267792422) 已通过。这补齐了编译单元增量的 Apple Linux 与 Xcode 交接托管证据，也验证了 Web 生产器版本检查修复。在本记录时点，[Rust Linux 互通工作流](https://github.com/johnsonlee/graphite/actions/runs/46267792423) 与[配对 benchmark](https://github.com/johnsonlee/graphite/actions/runs/46267792275) 仍在运行。这些运行不包含后续 APK 平台修复，也不构成正式性能验收。

Rust 工作流随后通过 fixture 互通和索引等价检查，但 1,039 项服务对照中有两项失败：OpenAPI 与 Swagger 文档包含新增的原生服务专属 `/api/facts` 路由。修复 `8886f839` 按已发布契约核验这条路径的完整定义，确认 JVM 文档没有广告该接口，并保留每条公共路径的严格对照。同一服务的两个文档别名必须一致。实际 HTTP 检查覆盖原生 inventory 和图未加载错误，覆盖检查也计入动态添加的路由。JSON 布尔值不能与数字判为相等。10 项定向测试和全部 1,042 项真实双服务对照通过；独立修改未知路径、布尔字段和公共描述的变体均被拒绝。源码相同的提交 `95795052` 的证据位于 `/private/tmp/graphite-openapi-parity.D2mQ7cHI/`。既有内部 `single` 来源占位例外仍明确报告，不属于本次修复。修复后的托管验证仍待完成。

## 4ff908af 的累计后续验证

[854ac069 benchmark](https://github.com/johnsonlee/graphite/actions/runs/46267792275) 已完成，正确性与 OOM 检查通过。原始证据已封存并与 GitHub artifact 哈希核对。两端使用相同的 64 个输入；73 组查询与响应哈希全部相等，8,898 份请求回执与完整响应字节长度及哈希一致，14 份 JVM 收据均不超过 4 GiB 且正常关闭。可信测试工具仍使用旧 writer，因此这不构成生产 facts 写入或性能验收。证据：`/private/tmp/graphite-854ac069-ci.NDRoKVDL/verification.json`。

`4ff908af` 的 JVM、Web 与 TCK 已通过。其配对 benchmark 也在相同的旧 writer 测试工具下通过正确性与 OOM 检查；计时仍仅供报告。报告与原始证据已核对 GitHub 哈希并封存于 `/private/tmp/graphite-ci-4ff908af.QbOVywOt/archives/`。Apple Linux 首次因发布插件解析失败而中断；保留原始失败后，仅重试失败 job，Linux 与依赖它的 Xcode 交接均通过。Rust 通过全部 1,042 项 HTTP 对照后，旧 MCP smoke 拒绝了新增的 `facts` 工具。修复 `8f706396` 保留精确工具顺序，核验完整输入 schema，并通过 stdio、HTTP MCP 与 REST 验证类型化 legacy inventory 和图未加载错误。完整本地 CI 步骤通过：1,042 项 HTTP 对照、39 项 MCP 检查，以及指标和 packed manifest 指纹断言。源码提交 `1223799c` 的证据位于 `/private/tmp/graphite-mcp-smoke.uyI9ER2A/`。本 smoke 不声称覆盖不可用的 generic inventory；该行为有单独的路由测试。

导致 #237 失败的既有 worker 计数竞态独立于 schema。[前置修复 #240](https://github.com/johnsonlee/graphite/pull/240) 将此前 #216 的修复带入 main。提交 `0528d1ef` 将本实现对齐为同样由任务自身管理计数，并加入确定性取消测试，避免两条分支合并后重复计数。全部 519 项 webgraph 测试通过且无跳过，其中 worker 测试八项；Detekt 通过，行覆盖率为 9,645/9,645。首轮 fixture 设置复用了已生成的输出目录，导致两项测试失败；保留该失败后，使用全新输出完整重跑通过。源码相同的提交 `aee54293` 的证据：`/private/tmp/graphite-worker-align.1iSYLIvO/final/`。这两个增量的累计托管验证仍待完成。

专用 Linux/arm64 环境已通过基线 `a65c8cb6` 与候选 `4ff908af` 的生产 writer 交接、真实 fork 资源采集检查及控制器测试。工具链和产物保留在已停止的 `graphite-schema-acceptance` VM 中。这些检查使用尚未合入的 harness `33a55039`，没有执行代表性性能负载，仅完成环境准备；正式验收仍须使用经审查的可信目标分支和匹配的多图测量。记录：`/private/tmp/graphite-schema-acceptance-preparation/`、`/private/tmp/graphite-linux-writer-handoff.XMA5RWjk/` 和 `/private/tmp/graphite-linux-controller-handoff.yqyUnCzi/`。

## 已完成的 CI 与收敛后的前置修改

产品提交 `6311b0d0` 的全部适用 CI 已通过。JVM job 验证七个模块行覆盖率为 33,194/33,194，原始覆盖率归档已独立核对。Rust 成功执行全部 1,042 项 HTTP 对照与 39 项 stdio／HTTP MCP 检查。配对 benchmark 通过七项 frontend、八项 native-real64 检查，没有 OOM。其基线与可信测试框架仍为 `a65c8cb6`，`performanceAcceptance` 为 false。证据：`/private/tmp/graphite-6311-jvm-coverage.a8V76e4P/`、`/private/tmp/graphite-6311-rust-job.log` 和 `/private/tmp/graphite-ci-6311b0d0.ZgCdDNsP/archives/`。

更新后的前置提交 `5a3fa902` 与 `4d68fb8c` 也已通过全部适用 CI。报告与原始归档已核对 GitHub 哈希、长度、ZIP CRC 和实际准备的源码树。每轮均通过七项 frontend、八项 native-real64 检查，没有 OOM。前者使用可信框架 `a65c8cb6`，后者使用 `5a3fa902`，均不提供分阶段资源验收。证据：`/private/tmp/graphite-237-5a3fa902-final/` 和 `/private/tmp/graphite-239-4d68fb8c-final/`。

worker 修复、生产写入适配器和分阶段计量收敛到以 main 为目标的 #239。#237 与 #240 保留为历史记录，不再是独立前置 PR。产品 #238 纳入这一合并后的分支及最新 main；集成检查须覆盖解决冲突后的测试配置和更完整的保存事实断言。审核依赖由此缩减为一个前置 PR 和一个产品 PR，但不豁免可信测试框架的独立审核，也不替代尚未完成的匹配多图性能／资源验收。

## 事实响应的取消边界

进一步检查发现，委托执行的 projection、evidence、coverage 和 qualification 操作在共同的最终取消检查前提前返回，因此响应构建期间发生取消后仍可能发布成功结果。现在所有事实操作在构建完响应、将其返回请求任务之前，都经过同一个最终检查点。

确定性回归通过两个选定图执行七种操作路径，在响应发布检查点注入取消。恢复原来的检查位置后，projection 用例因发布已取消的响应而失败；恢复修复后，全部 22 项事实测试和 165 项 Explore 库测试通过。包级库 Clippy 与格式检查通过。初版测试对工作检查次数的假设受缓存和索引影响，失败尝试另行保留。最终证据为 `/private/tmp/graphite-facts-final-cancellation-{mutation,final,lib,clippy}.log`。

这些检查证明共同的响应发布边界，不证明真实 64 图的传输层取消或性能验收。正在运行的配对测量使用修复前的冻结产品 `dd9b10f4`。独立的真实 64 图 HTTP 超时／断连与容量恢复检查已准备但尚未运行，不能从这些单元测试推断其结果。

## 本地配对完成与真实 64 图取消

Linux/arm64 配对 `a65-dd9-b372-20261130-a` 以零退出码完成，七项 frontend 和八项 native 检查通过。身份仍为基线 `a65c8cb6`、候选 `dd9b10f4`、测试框架 `b372b054`。两端都重新构建真实 64 图，并在 4 GiB 内完成整包正确性检查。全部 73 条查询文本及完整响应哈希一致，容量恢复和 OOM 检查通过。这不构成性能验收通过。

| 阶段 | CPU 秒，基线 → 候选 | 进程峰值 RSS 字节，基线 → 候选 |
| --- | --- | --- |
| 真实 64 图构建／保存 | 293.890036 → 364.410523 | 4,312,576,000 → 4,488,159,232 |
| 加载至 registry 就绪 | 24.07 → 24.11 | 3,958,075,392 → 14,371,168,256 |
| 首次 oracle 窗口 | 1.51 → 1.55 | 5,136,424,960 → 14,421,762,048 |
| 四 worker pressure | 8.30 → 8.29 | 5,199,253,504 → 14,450,245,632 |

构建 CPU 观测增加 70.520487 秒（24.0%），超过 5% 限额；native 各阶段 RSS 均超过限额。73 项 pressure p50 中有 30 项上升，p95 中有 33 项上升。例如 relationship-histogram p95 从 89.661 增至 108.174 ms（+18.514 ms）。这是一次固定 A→B 观测，宿主后台负载已记录，不声称磁盘冷缓存。正确性 PASS 或其他指标的改善均不豁免剩余资源／延迟要求。完整报告与 native 原始证据归档为 `/private/tmp/graphite-a65-dd9-phase-observations/completed-evidence.tar.gz`，SHA-256 为 `e43ba27c1215c63fa47e52079fecc3f17e85aaa82038c002ae1dc71086c118cf`。

该轮结束后，`8bb27a95` 的 release 二进制使用候选保存的 64 图，通过独立的仅正确性检查。一个已接受的全图事实请求超时，返回 HTTP 504 与 `execution_complete:false`。另一个已接受请求持有共享容量（并发请求收到 HTTP 429）；在响应可读前发送 TCP reset 后，cancelled 计数增加，容量恢复。每次中断后的恢复查询均返回全部 64 个与持久化内容精确一致的 ResolutionContext 记录。指标证明请求已接受并持有 permit，不证明中断前扫描了多少记录。二进制 SHA-256 为 `6e5c0cc32f19e39b6cbe4b4d3b4738048ddd684847b5ded92863b34eddcd18cd`；原始证据与配对归档同目录，名为 `facts-cancellation-8bb.tar.gz`，SHA-256 为 `c7103ea06dc7776f7eb4ce4c10994581d45208d1646e1421645c3f389c6c602d`。

当前提交的 Rust CI 还暴露了一个不确定的存储取消测试：随机 key 索引探测改变了两次运行的 checkpoint 总数，导致测试有时根本没有发出取消。`c79f2a54` 改为定位最终 payload 验证边界，保留回滚、binding 和重试断言。全部七项 federation 测试及定向 Clippy 通过；原始 CI 失败保留在 `/private/tmp/graphite-8bb27a95-rust-failed.log`。该测试修复仍需 hosted 验证。

## Native 内存恢复与剩余资源检查

后续两项改动在保留快照完整性的同时释放临时读取器内存。`f212a640` 通过身份与捕获代一致的临时文件描述符流式计算指纹；`f78f924f` 为解码器提供独立映射，解码器释放后即可释放对应页面。原始代仍被固定，路径替换或 unlink 后保留回退。所有权、替换、截断及取消检查通过。完整测量和限制见[实验记录](cross-graph-cypher-optimization-attempts.md)中的尝试 058–059。

使用一致显式编译目标的 a65/f78 real64 运行通过全部正确性/OOM 检查，并独立验证了 9,218 个完整响应，包括全部 73 组查询/响应及实际 64 图范围。加载、首次使用及压力阶段的 RSS 增量均低于 0.5%。但首次使用 CPU 为 1.32 → 1.81 秒（+0.49 秒）；压力 p50 在 50 个用例中增加，p95 在 39 个用例中增加。内存恢复不证明 CPU 或延迟验收通过。同一二进制的对照也表现出延迟波动，但不豁免候选的限制。

候选 `7e46c069` 另以有界内存缓存 JVM 私有 key 校验索引的槽位表。核心测试、完整行覆盖及选定的生产发布测试通过。其配对 real64 构建和完整 JAR 正确性运行随后在 4 GiB 下通过全部七项检查。real64 CPU 为 300.665040 → 366.647771 秒（+65.982731 秒，+21.9456%），峰值进程 RSS 为 4,713,189,376 → 4,607,090,688 字节（-106,098,688 字节）。CPU 仍超出独立的 5% 限制。缓存的增量收益尚未证实，不能用先前另一次运行隔离归因。构建 CPU 回归仍未关闭。证据位于 `/private/tmp/graphite-a65-7e46-frontend/`。这些检查继续采用已接受的 `a65c8cb6` 基线及独立的操作/资源边界。

该精确提交的 [JVM workflow](https://github.com/johnsonlee/graphite/actions/runs/46366247355) 和 [Rust workflow](https://github.com/johnsonlee/graphite/actions/runs/46366247339) 均通过。七个 JVM 模块合计覆盖 33,310/33,310 行。artifact 包含覆盖率而非 JUnit 测试总数，不以先前计数替代。Rust 通过全部 1,042 项 HTTP 对比和 39 项 MCP 检查，并实际执行通过最终验证取消/回滚、零上限跨图计数、带 scope 的引用关联及依赖绑定分页测试。这补齐了 `c79f2a54` 的 hosted 验证。日志、artifact 身份及精确测试行记录在 `/private/tmp/graphite-7e-ci-evidence-summary.json`；覆盖率 ZIP 的 SHA-256 为 `f1cb05ee22ec0e2b25923e39aee89d081bb5cf1fade36c5e3f91bf79f0e731dc`。这些正确性结果不关闭剩余资源和延迟要求。

[Hosted benchmark](https://github.com/johnsonlee/graphite/actions/runs/46366247328) 随后通过全部七项前端和八项 native 检查。其产品基线及可信 harness 均为 `b372b054`，候选为 `7e46c069`，不同于已接受的回归前性能基线。独立归档检查验证全部 8,898 个完整响应收据、73 组精确查询/响应、实际 64 图请求范围及未增加的 OOM 计数。前端两侧均完成新建的生产 build/save/readback 及完整 JAR 正确性检查，各有七份 4 GiB/G1 收据。证据位于 `/private/tmp/graphite-7e-benchmark-ci/`；原始 ZIP 的 SHA-256 为 `7b5fa6fafee75cb8e2ebb95f254761bb10507fe283098200dd88077c154675c3`。Hosted 耗时继续仅作报告。

## 有界事实 JSON 编码：正确性完成，资源观测受竞争影响

候选 `35660326e542f5459e208d9cae74a853c62448b5` 仅改变事实 JSON 写入／编码的缓冲策略。Gson 配置、严格 Unicode 处理、4 MiB 字节上限、JSON 解析、引用检查及最终发布校验保持不变。全部 528 项 webgraph 测试通过，无失败或跳过，行覆盖为 9,735/9,735，Detekt 通过。测试覆盖独立字节期望、旧 writer 对照、Unicode／surrogate 处理及精确大小边界。这是正确性证据，不是分配量或性能收益。

配对运行 `a65-35660326-frontend-20261130-a` 使用已接受的基线 `a65c8cb6`、可信测试框架 `b372b054`、原基线 JMH jar 和四个已封存输入。全部七项前端正确性／堆／覆盖／OOM 检查通过。两端均重新构建并读回真实 64 图，完成完整 Tika/Hive/Kotlin JAR 正确性检查，各产生 15 份在 4 GiB G1 下正常关闭的收据。完整 JAR 耗时不作为性能证据。

| 真实 64 图构建至可用保存／读回 | 基线 → 候选 | 绝对变化 | 相对变化 |
| --- | ---: | ---: | ---: |
| CPU 总秒数 | 505.192482 → 531.980286 | +26.787804 | +5.3025% |
| 进程峰值 RSS 字节 | 4,039,364,608 → 4,354,433,024 | +315,068,416 | +7.7999% |
| JMH 经过毫秒数 | 377,289.044820 → 404,057.321782 | +26,768.276962 | +7.0949% |

两份资源收据均为 `executionValid:true`，但该配对不构成正式性能／资源验收。宿主上的外部 PR229 基准进程（PID 87584，16:23:02 KST 启动）生命周期与本轮重叠；保留的快照记录了 95.5% CPU、10,682,272 KiB RSS 及宿主内存压缩压力。这不证明每秒竞争程度相同，不能归因全部基线增量，也不能据此认定此前运行受影响。两项负载均未被停止。观测中的 CPU 与 RSS 比值各自超过 5%，竞争环境也使其无法用于归因 Attempt327 的收益。其增量收益仍未证实，不声称恢复或放宽限额。后续测量前须检查整个宿主及 guest 的竞争负载。Native 查询验收仍独立进行。

运行后检查确认全部消费产物哈希、已提交源码及产品身份匹配，并确认候选 jar 包含且调用新 writer。证据位于 `/private/tmp/graphite-a65-35660326-frontend/`，包含宿主快照与限制说明。完整归档 SHA-256 为 `b06682cf4d4bd6c81a532c23fc5561433e5c6b369b99ad8044b93663419f8cd3`；图清单归档 SHA-256 为 `b067d9629fca3f1d4470ea88a6fa9ab8f5d693bf822f3b14e84b6783c4a97d8a`。包含完整保存图的整轮产物现保留在 `/private/tmp/graphite-frontend327-preserved/run/`。删除唯一获准的 guest 副本前，独立源／目标清单验证全部 3,579 个文件的长度、SHA-256、权限及修改时间一致，并确认当前 native／前端输入引用为零。迁移及容量收据位于 `/private/tmp/graphite-frontend327-preserved/`。假设、本地验证及保留决定见[优化记录](webgraph-optimization-attempts.md)的 Attempt327。


另已独立检查当前候选的 hosted 正确性。[JVM 运行](https://github.com/johnsonlee/graphite/actions/runs/46373394849)与 [Rust 运行](https://github.com/johnsonlee/graphite/actions/runs/46373394698)检出合并提交 `7e65ad96`，其 Git tree 与 `35660326` 完全一致。七个 JVM 模块均执行测试，覆盖 33,331/33,331 行；成功的 CI 日志不提供逐项 JUnit 计数。Rust release workspace 报告 1,229 项通过、零失败，一项需要单独配置生产服务与持久图的容量测试被忽略。Schema 契约、投影、资格、系统推导、federation 及六项原生输入测试均通过，真实 JVM/Rust 互读、1,042 项 HTTP 对比及跨三图的 39 项 MCP 检查也通过。这些证据不替代单独要求的生产容量或多图性能检查。证据与哈希保存在 `/private/tmp/graphite-356-ci-evidence-summary.json`；覆盖率 artifact SHA-256 为 `321e130bf33efa8b17eb0f85355f8430c26eb8127b455c4b633e671a6e5fe08d`。

[356 hosted benchmark](https://github.com/johnsonlee/graphite/actions/runs/46373394780) 随后通过全部三个任务，包括最终回归门禁：七项前端及八项 native 检查通过。基线与可信测试框架为 `b372b054`，候选为 `35660326`。独立检查确认全部 8,898 份完整响应与长度／哈希收据相符，全部 73 组基线／候选查询响应完全一致，请求实际覆盖 64 图。两端均完成新建 real64 和完整 Tika/Hive/Kotlin 读回，各有七份符合 4 GiB 上限的 JVM 收据，OOM 计数保持为零。Hosted 环境不允许创建专属 cgroup，两端构建 CPU 均不可用；不能解释为零或资源验收通过。所有耗时仍仅作报告。证据为 `/private/tmp/graphite-356-benchmark-ci/verification.json`；原始归档 SHA-256 为 `02a2524d5d7d42ff03da610ed69186d81e369dab73a98e89c14525e9e10f46bb`。

## 后续修复：系统影响查询的目标类型

静态审计发现，了解 profile 的 `system_impact` 边界把已解码视图中的任意引用都接受为 handler，因此可读取的 SystemView 或 ServiceRevision 也能得到成功的影响结果。该边界现要求精确的 static-route Handler 定义，再调用通用 resolver；原有引用检查仍验证记录存在。它不要求该 handler 在目标服务中已有被观察到的 provider。新增 HTTP/MCP 用例拒绝上述两种可读取的错误类型，并保留合法 handler 在所选服务中没有 provider 的情况，包括未解决的覆盖状态，而非错误的精确零值。[当前 Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46379239260) 随后通过。日志明确记录两个新增 HTTP/MCP 用例及两个现有系统 API 用例实际执行成功。该 workflow 还通过 1,042 项 HTTP 对比及跨三图的 39 项 MCP 检查。这补齐该正确性缺口，不代表剩余资源／延迟要求已经满足。原始日志为 `/private/tmp/graphite-cde-rust-ci.log`，SHA-256 为 `53ac919625de97955dc7669ab3853e178b6b715c0ff9bd117f29a9c14605c507`。

## 当前 native 资源与延迟结果

按原协议执行的 a65→`cde07c1b` 64 图配对通过全部八项正确性／覆盖／OOM 检查，独立验证了 9,218 份完整响应及 73 组精确查询响应，全部 3,535 项前后封存检查匹配。加载 CPU 为 23.31→24.21 秒（+0.90 秒），首次查询 CPU 为 1.33→1.79 秒（+0.46 秒），C4 压力 CPU 为 8.56→8.27 秒（-0.29 秒）。首次查询 CPU 超过其 5% 限制；其他 CPU 窗口和全部三个 RSS 窗口满足各自独立限制。C4 p50 有 37 项上升，p95 有 32 项上升；最大 C4 p95 增量出现在 broad-all-64/global-wide-four-properties，为 3.558823→22.867182 毫秒（+19.308359 毫秒）。全部样本及独立重算的分位值保存在 `/private/tmp/graphite-a65-cde07c1b-explicit-native/`。该结果为性能验收未通过，不是新增正确性缺口，也不构成放宽限制的理由。[优化记录](cross-graph-cypher-optimization-attempts.md)保留完整边界、后台负载观察、页面状态诊断和资源测量。构建验收仍独立进行。

[当前 hosted benchmark](https://github.com/johnsonlee/graphite/actions/runs/46379239349) 也已通过全部三个任务：七项前端及八项 native 检查通过。独立检查验证了 8,818 份完整响应收据（68 个用例符合原有独立阶段条件）、73 组精确查询响应及实际 64 图请求范围。两端均完成新建 real64 和完整 Tika/Hive/Kotlin 读回，各有七份符合 4 GiB 上限的 JVM 收据，OOM 计数保持为零。基线／可信测试框架为 `b372b054`，候选为 `cde07c1b`。Hosted 构建 CPU 仍因 cgroup 权限而不可用，耗时仅作报告。证据为 `/private/tmp/graphite-cde-benchmark-ci/verification.json`；原始 artifact SHA-256 为 `11906db9513010d82f5b9a4224e337b76b8e94774e1dae64dfc4b71c40a676a5`。这些结果不推翻上面的本地资源／延迟未通过结论。

## Attempt 061 的 native 配对结果

`b372b054` 驱动将已接受的基线 `a65c8cb6` 与候选 `b28e38e8` 配对。每个查询均使用全部 64 张图。两端各自执行原有 73 个用例，每个用例首次执行一次、预热两次，随后在四并发下执行 20 次，独立执行 40 次。八项正确性、范围及 OOM 检查均通过。独立核验确认 9,218 份完整响应与收据匹配，73 个用例的首次响应逐项完全相同。全部 584 个逐用例分位值重算一致，六个资源窗口均已对照原始 CPU 计数和 RSS 读数。运行前后 3,537 项输入封存检查均通过。

| 阶段 | CPU 秒数，a65 → b28（变化） | 进程峰值 RSS 字节数，a65 → b28（变化） |
| --- | --- | --- |
| 加载至图注册表就绪 | 25.83 → 24.01 (−1.82, −7.05%) | 3,956,731,904 → 3,970,523,136 (+13,791,232, +0.35%) |
| 首次查询 | 1.31 → 1.75 (+0.44, +33.59%) | 5,140,205,568 → 5,141,127,168 (+921,600, +0.018%) |
| 四并发查询 | 8.42 → 8.48 (+0.06, +0.71%) | 5,192,810,496 → 5,197,557,760 (+4,747,264, +0.091%) |

首次查询 CPU 超过该阶段独立的 5% 上限。其中用户态 CPU 从 1.23 增至 1.64 秒，内核态从 0.08 增至 0.11 秒。注册表就绪耗时 24,740.845 → 22,897.491 毫秒，从启动至读完全部首次查询响应耗时 25,250.602 → 23,576.791 毫秒。四并发下，73 项中有 41 项 p50 变慢、38 项 p95 变慢。最大 p50 增量为 `shape-traverse-filtered`，15.968 → 23.286 毫秒（+7.318 毫秒）。最大 p95 增量为 `targeted/global-wide-class-pair`，17.027 → 25.327 毫秒（+8.300 毫秒）。独立执行时，有 41 项 p50 变慢、39 项 p95 变慢。

**结论。** 累积候选的 native 性能验收未通过，Attempt 061 保留待调查。本次首次查询用户态 CPU 比 a65 多 0.41 秒，先前 `cde07c1b` 的独立配对也多 0.41 秒。两轮运行分别采集基线，尚无证据证明本次改动带来增量收益。构建与保存仍需单独验收。原始响应、逐用例样本和宿主活动记录保存在 `/private/tmp/graphite-a65-b28e38e8-explicit-native/`。归档 SHA-256 为 `519c1425fda31641bb1660cd653e7d430cb9e3053479cb3a02a6ff566b4702d0`。

### 交换两组图目录的诊断

第二次运行交换了原有两份 64 图清单。清单路径和哈希随之对调，每个二进制的 SHA-256、源码树和产品身份均保持原值。合并两轮结果后，每个组合各有一次首次查询 CPU 观测。

| 二进制 | 原 BASE64 目录 | 原 HEAD64 目录 |
| --- | ---: | ---: |
| `a65c8cb6` | 1.31 秒 | 1.46 秒 |
| `b28e38e8` | 1.30 秒 | 1.75 秒 |

两个二进制读取 HEAD64 时均使用了更多 CPU。物理文件位置、附加事实文件、运行时段及固定的两端执行顺序限制了因果归因。交叉运行前后全部 3,537 项输入封存检查通过，9,218 份响应收据及 73 组查询结果均精确匹配。两个二进制各自的 73 份首次查询响应也与原运行的哈希逐项相同。原性能验收未通过的结论保持不变。证据保存在 `/private/tmp/graphite-a65-b28-crossed-inputs/`。原始归档 SHA-256 为 `dda4439ab9e0bdfe97bc3ed649c837dcc091f3f9a26f6d0baf10a1d9c0439f9a`。

### 同一二进制读取字节完全相同的图文件

封存的 `b28e38e8` 二进制先读取原始 HEAD64 目录，再读取 64 个独立目录。每个独立目录通过硬链接引用 BASE64 的 23 个旧格式文件和 HEAD64 的 9 个事实文件。全部 2,048 个文件的长度和 SHA-256 均与 HEAD64 对应文件一致。首次查询 CPU 从 1.63 秒降至 1.41 秒（用户态减少 0.22 秒，系统态持平），加载 CPU 从 22.88 秒升至 24.00 秒，压力查询 CPU 从 8.49 秒降至 8.31 秒。固定顺序的一次配对无法区分文件位置、运行顺序和缓存状态的影响。Attempt 061 的性能收益仍未得到验证，累积候选仍未通过性能验收。

运行前后全部 5,587 项输入封存校验通过。9,218 份完整响应收据均通过校验，两端的 73 项查询均覆盖全部 64 图，结果逐一匹配正式运行。创建硬链接使 2,048 个原始文件的链接计数各增加一，`ctime` 随之变化。准备阶段归档的 SHA-256 为 `d41a2a4237558a8dda0b185b5cd79c379a1af573b31ef4dad7b2633703167b6b`，运行证据归档的 SHA-256 为 `0989f10c7cb1a44fe2ed7505dd815e8ff08e4f324a537b6b3a756fa173dc9343`。

### b28 hosted 正确性与 fixture 执行缺口

`b28e38e8` 的 [JVM 工作流](https://github.com/johnsonlee/graphite/actions/runs/46389386813)和 [Rust 工作流](https://github.com/johnsonlee/graphite/actions/runs/46389386843)均通过，实际 merge checkout 的源码树与候选一致。七个 JVM 模块实际执行测试和 Detekt，覆盖 33,331/33,331 行；完整 Tika/Hive/Kotlin 正确性检查也实际执行。Rust 日志确认 1,042 项 HTTP 对比、39 项 MCP 检查、两项 Handler 回归及真实 JVM/Rust portable-facts 互通通过。证据为 `/private/tmp/graphite-b28-ci-evidence-summary.json`。

新增 ordered-certificate 测试只出现在普通单元测试阶段，缺少 fixture 时会提前返回，后续持久化图阶段的命令没有运行它们。因此，这次 hosted 通过不能替代此前本地绑定真实图的验证。后续工作流修正会在检查真实图文件存在后运行整个 ordered-validation 测试模块。Actionlint 已通过，新 CI 命令的实际执行仍待验证。现有 CI 图有 48,846 个节点，但日志未打印 CallSite 数量，测试所需的 CallSite 超过 1,024 个这一前提仍待在该图上验证。b28 的 hosted benchmark 此后已完成；native 和构建性能验收仍未完成。

### `0434df9b` 的原始 64 图配对

冻结的 release CLI 和 a65 使用原始 BASE64 和 HEAD64 清单，按受信任的 b372 协议各运行一次。73 项查询每项均覆盖全部 64 图。73 对响应逐一精确匹配，全部 9,218 份完整响应收据通过长度和 SHA-256 校验，容量与 OOM 检查通过。独立复核重算了 584 个逐查询分位数和六个 CPU/RSS 窗口。驱动在运行前后均核验了全部 3,539 项输入封存记录。

| 阶段 | CPU 秒数，a65 → 0434 | 进程峰值 RSS 字节数，a65 → 0434 |
| --- | --- | --- |
| 加载至图注册表就绪 | 24.87 → 26.21 | 3,958,415,360 → 3,967,209,472（+0.222%） |
| 首次查询 | 1.75 → 1.72 | 5,134,155,776 → 5,143,830,528（+0.188%） |
| 压力查询 | 8.55 → 8.22 | 5,183,717,376 → 5,184,061,440（+0.007%） |

**累积候选的 native 性能验收未通过。** 加载 CPU 增加 1.34 秒（+5.388%），超过 5% 上限。用户态 CPU 从 19.11 降至 18.70 秒，系统态 CPU 从 5.76 升至 7.51 秒。图注册表就绪用时从 23,670.97 增至 26,314.76 毫秒，启动至首次查询响应全部读完从 24,386.89 增至 26,980.19 毫秒。该配对无法把加载差异归因于本次校验改动，也无法证明相对 b28 的增量收益。运行记录了宿主机后台活动，文件系统缓存状态未受控制。

四并发压力下，p50 有 40 项变快、33 项变慢，p95 有 39 项变快、34 项变慢。关系直方图 p95 从 98.02 增至 108.65 毫秒（+10.63），宽范围包装式大小写不敏感去重查询从 50.39 增至 57.06 毫秒（+6.67）。单独重复执行各项多图查询时，p50 有 43 项变快、30 项变慢，p95 有 47 项变快、26 项变慢。`shape-with-aggregate` 的 p95 从 45.39 增至 69.36 毫秒（+23.97）。本轮未测构建和保存。完整证据归档的 SHA-256 为 `fc8f9bbb5ca8f75a37b431d2b1b4fb5e68c14b16e214e9a97bb378884f5e9f28`。

### b28 hosted benchmark 审计完成

[b28 benchmark](https://github.com/johnsonlee/graphite/actions/runs/46389386782) 的三个任务均通过。独立检查验证了 8,898 份完整响应收据（69 个用例符合独立重复阶段条件）、73 组精确查询结果及实际 64 图范围。七项前端和八项 native 检查通过；每端均有七份实际 4 GiB JVM 正常退出收据，并完成完整 Tika/Hive/Kotlin 正确性检查。源码树、产品身份和全部七项可信 overlay 均与准备记录匹配。基线和测试框架为 `b372b054`，不同于已接受的 a65 性能基线。构建 CPU 因 cgroup 权限不可用，hosted 耗时仅作报告。证据为 `/private/tmp/graphite-b28-benchmark-ci/verification.json`；原始归档 SHA-256 为 `bda73282cf2a1947f6b0a3971eeb1d1e1a2fe85692430cb96ea62d277a9bdfe5`。这不验证后续 0434 CI，也不关闭本地性能验收。

### 同一批 64 图上的首次查询校验工作量

在 HEAD64 上，两个加探针的版本各按四并发执行一轮 73 项首次查询。有序索引校验和标量校验这两个方法合计执行的完整记录边界检查从 `b28e38e8` 的 17,240,027 次降至 `0434df9b` 的 11,906,284 次，少 5,333,743 次。其中，有序索引校验的完整检查从 12,188,113 次降至 7,100,826 次，独立标量校验从 5,051,914 次降至 4,805,458 次。有序索引校验中仅读前缀的次数从 7,597,277 增至 13,245,773。按图比较，完整检查在 41 个图上减少，20 个持平，3 个增加。44 个图由有序索引校验率先发布标量校验成功结果。候选版本执行的 60 次标量扫描均已计入，其中 40 次完成时已有其他校验发布结果。

两端分别返回全部 73 项预期响应，共 146 份完整响应体均与正式运行结果一致。前后全部 3,539 项原始输入封存校验通过。所有校验事件均可映射到这 64 个图，无计数溢出或未完成的校验。保留 Attempt 062 的依据是本轮执行中这两个方法的完整检查确有减少。探针可能影响调度，增量 CPU 和延迟收益仍待证明，累积性能验收仍未通过。原始证据归档的 SHA-256 为 `66fdbadeb6311873b2914ae701c3c3b76086e9f5c3635f9f0e9b4400083b4b8b`。

### `c0a17eaa` 的原始 64 图配对

未加探针的候选版本和 a65 分别使用原始 HEAD64 和 BASE64 图目录，按受信任的 b372 协议各运行一次。73 对查询结果逐一精确匹配，每项查询实际覆盖全部 64 图。9,218 份完整响应收据全部通过长度和 SHA-256 校验，3,541 项输入封存在运行前后均通过校验，容量及 OOM 检查通过。独立复核重算了 584 个逐查询分位数和全部六项 CPU/RSS 指标。

| 阶段 | CPU 秒数，a65 → 候选（变化） | 进程峰值 RSS 字节数，a65 → 候选（变化） |
| --- | --- | --- |
| 加载至图注册表就绪 | 24.83 → 25.44（+0.61 秒，+2.46%） | 3,968,176,128 → 3,974,778,880（+6,602,752 字节，+0.166%） |
| 首次查询 | 1.75 → 1.69（−0.06 秒，−3.43%） | 5,143,482,368 → 5,153,882,112（+10,399,744 字节，+0.202%） |
| 压力查询 | 8.43 → 8.68（+0.25 秒，+2.97%） | 5,197,242,368 → 5,198,680,064（+1,437,696 字节，+0.028%） |

**六项 native 资源指标均在各自的 5% 限制内，查询延迟验收未通过。** 图注册表就绪用时从 24,377.51 增至 25,028.02 毫秒，启动至首次查询响应全部读完从 25,089.51 增至 25,675.17 毫秒。四并发压力下，p50 有 29 项变快、44 项变慢，p95 有 25 项变快、48 项变慢。分组计数的 p95 从 89.88 增至 110.03 毫秒（+20.15），关系直方图从 102.00 增至 114.30 毫秒（+12.30），WITH 聚合从 101.14 增至 108.50 毫秒（+7.36）。单独重复执行同一批 64 图查询时，p50 有 24 项变快、49 项变慢，p95 有 35 项变快、38 项变慢。单独执行时 p95 增幅最大的是遍历计数，从 34.99 增至 36.44 毫秒（+1.45）。

这次与 a65 的累积配对无法单独归因 Attempt 063 的影响。文件系统缓存状态未受控制，运行期间记录了宿主机后台活动。构建与保存使用独立的测量边界。完整证据归档的 SHA-256 为 `3ddf5f44e1f7e12f3b0b003b832dd29af70730cec29476cd20f6767b55c7dac6`。

### `c0a17eaa` 的生产构建与保存配对（Attempt328）

可信 b372 前端协议对已接受的 `a65c8cb6` 基线执行了一次配对，复用原始基线 JMH jar 和四个已封存输入。两端均使用 guest JDK 17.0.21.1+2、4 GiB G1。全部七项正确性／堆／覆盖／OOM 检查通过：重新执行真实 64 图生产构建，直到可用图保存及映射读回完成，并完成完整 Tika/Hive/Kotlin 正确性检查。每端均有 15 份有效的 4 GiB 正常退出收据。完整 JAR 耗时不作为性能证据。

| 真实 64 图构建至可用图保存／读回 | a65 | 候选 | 变化 |
| --- | --- | --- | --- |
| CPU 秒 | 302.441468 | 366.517070 | +64.075602 秒（+21.19%）：超过 5% 上限 |
| 峰值进程 RSS 字节 | 4,023,689,216 | 3,745,009,664 | −278,679,552 字节（−6.93%）：在限制内 |
| 单次执行墙钟毫秒 | 237,189.889 | 280,997.543 | +43,807.654 毫秒（+18.47%）；每端一个样本 |

两份阶段资源收据均有效，边界覆盖 setup 至可用图保存及映射校验完成。CPU 包含专属 fork 及其后代，RSS 为 fork 进程峰值。较低的 RSS 不能抵消 CPU 超限。本次对 a65 的累计比较不能隔离 Attempt328 相对前一候选的收益，不声称增量收益或整体恢复，也不提供查询 p50/p95 证据。

启动前检查覆盖整个宿主和 guest，并保留从启动前到终止的 74 份进程快照，最大间隔 10.63 秒。采样未观察到竞争的基准或编译器；宿主仍存在 mediaanalysisd／coreaudiod／autopilot 等日常后台活动。采样不能证明全程独占环境，文件系统缓存状态也未受控。本任务已完成工作的 idle Gradle daemon 经核实后在预检前退出；无关的长期 idle Graphite 服务保持运行。本轮未重启，也未从重试中挑选结果。

运行后检查验证了冻结的干净源码及全部 28 个消费产物。guest 构建的候选 jar SHA-256 为 `90a33059d17b947707222507522b1bb7b54f594cb8797c33490f64695edcf4dd`；宿主构建的准备产物未参与测量。已确认 unit 终止且无残留 Java／frontend 进程。精简证据及独立审计位于 `/private/tmp/graphite-frontend328-run/`；精简归档 SHA-256 为 `6f19f39899468244701bfb36e302a8342d1fe55d989e1603e1a4a491f7069a63`。包含完整保存图的整轮产物已迁移到 `/private/tmp/graphite-frontend328-preserved/run/`，以释放 guest 容量。删除 guest 副本前，独立的源／目标清单验证全部 3,579 个文件的长度、SHA-256、权限及修改时间一致，并确认当前 native／前端输入引用均不位于该目录内。迁移及容量收据位于 `/private/tmp/graphite-frontend328-preserved/`。

### `c0a17eaa` 的 hosted 验证

该版本的 [Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46400193534) 与 [JVM CI](https://github.com/johnsonlee/graphite/actions/runs/46400193595) 均通过。全部 15 项有序索引测试使用持久化 fixture 执行，JVM 行覆盖包含 webgraph 的全部 9,750 行。

[已完成的 benchmark](https://github.com/johnsonlee/graphite/actions/runs/46400193530) 比较了可信 b372 与 c0。独立产物核验检查了 8,898 份完整响应体及收据、全部 73 对带类型的结果和查询身份、实际 64 图范围、568 个逐查询 nearest-rank 分位数以及六个资源窗口。七项 frontend 与八项 native 检查全部通过，包括三个完整 JAR 正确性用例和每端七份 4 GiB 正常退出收据；OOM 计数未变。源码树、规范化产品身份及七项可信覆盖文件均与记录的版本匹配。

证据产物 SHA-256 为 `2318eec0c350c4beb33fca822ac89f258d12c44a9fc38defc7f6fb1728f13cf7`；独立核验收据位于 `/private/tmp/graphite-c0-benchmark-ci/`。由于 cgroup 访问被拒，hosted 构建 CPU 不可用。Hosted 耗时仍仅供报告，不能替代上述以 a65 为基线的资源及延迟验收。检查时，c0 有 13 项成功、两项跳过，GitHub 状态为 CLEAN/MERGEABLE；这不代表最终性能验收通过，也不覆盖后续候选。

### `691c7734` 的原始 64 图 native 配对

冻结的 release CLI 与 a65 分别读取原始 HEAD64 和 BASE64 目录，使用受信任的 b372 驱动。73 对查询结果逐一精确匹配，每项查询实际覆盖全部 64 图。9,218 份完整响应收据、3,543 项运行前后输入封存、容量和 OOM 检查均通过。独立复核重算了 584 个逐查询分位数及全部六项 CPU/RSS 指标。

| 阶段 | CPU 秒数，a65 → 候选 | 进程峰值 RSS 字节数，a65 → 候选 |
| --- | --- | --- |
| 图注册表就绪 | 24.40 → 22.44（−1.96 秒，−8.03%） | 3,970,670,592 → 3,979,632,640（+8,962,048 字节，+0.226%） |
| 首次查询 | 1.50 → 1.56（+0.06 秒，+4.00%） | 5,146,394,624 → 5,148,614,656（+2,220,032 字节，+0.043%） |
| 压力查询 | 8.29 → 8.26（−0.03 秒，−0.36%） | 5,189,738,496 → 5,194,092,544（+4,354,048 字节，+0.084%） |

**六项资源指标均在各自的限制内，查询延迟验收未通过。** 图注册表就绪用时从 23,409.19 降至 21,673.23 毫秒，启动至首次查询响应全部读完从 24,103.68 降至 22,373.61 毫秒。四并发压力下，p50 和 p95 均为 34 项变快、39 项变慢。单独重复执行同一批多图查询时，p50 有 17 项变快、56 项变慢，p95 有 20 项变快、53 项变慢。四并发下关系直方图的 p95 从 102.696 降至 101.403 毫秒，分组计数从 101.128 增至 101.150 毫秒；单独执行时分组计数的 p95 从 50.871 增至 54.302 毫秒。

覆盖全部 64 图的四属性查询在四并发下的 p95 从 2.948 增至 48.551 毫秒（+45.603）。两端各执行 20 次，基线有 1 次超过 40 毫秒，候选有 2 次，第二慢的请求即决定该组 p95。最大值从 46.850 增至 48.602 毫秒，单独执行时 p95 从 0.757 降至 0.756 毫秒。WITH 聚合的四并发 p95 从 86.682 增至 98.052 毫秒（+11.370），单独执行时 p95 从 65.628 增至 65.638 毫秒。两个查询在两端所有重复执行中各自返回相同的响应体，大小分别为 42,038 和 45,026 字节。慢响应期间有其他查询在途，客户端收据无法分辨调度等待、引擎计算与序列化各自耗时。宿主机后台活动已记录，文件系统缓存状态未受控制。这次累积配对不能证明 Attempt 064 单项带来延迟收益。完整证据归档的 SHA-256 为 `1ff44b6ffc4bf3b46568ac71c4ce0b3798ae43d096a6039b6d874590fe7b5fc2`。

### `691c7734` 的 hosted 验证

[Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46405656630) 和 [JVM CI](https://github.com/johnsonlee/graphite/actions/runs/46405656706) 已通过。实际检出的合并版本 `733f7105d907d8cd3f77f90868f65aeb47c954be` 与候选具有相同源码树 `68b4aae4135a1ccff910df7077ca17c3c41d49db`。持久化 fixture 阶段实际执行了全部 29 项 partition 测试，包括新增的代表行顺序测试及反向边覆盖，以及全部 15 项有序校验测试。JVM 覆盖率包含全部 9,753 行 webgraph 代码。成功的 hosted 运行不发布模块测试 XML，因此不把另一次本地运行的测试数量当成本次模块测试数量。

[已完成的 benchmark](https://github.com/johnsonlee/graphite/actions/runs/46405656531) 比较了可信 b372 与 691。独立验证检查了 8,978 份完整响应正文及收据：基线 4,449 份、候选 4,529 份，其中单独重复执行的收据分别为 2,760 和 2,840 份。全部 73 项配对的带类型结果及查询身份一致，请求实际覆盖 64 图。审计独立重算了 572 个逐查询最近秩分位数及六个 CPU/RSS 资源窗口。全部七项 frontend 和八项 native 检查通过；每端完成三个完整 JAR 正确性用例，并留下七份 4 GiB 正常退出收据，OOM 计数未变。产品源码树、规范身份及全部七个可信 b372 overlay 均与准备记录一致。

证据位于 `/private/tmp/graphite-691-benchmark-ci/verification.json` 和 `quantile-verification.json`；证据 artifact 的 SHA-256 为 `bf8eb5dea1cf39593a9a4360885e931e23b503833911a8b78b844abae608af43`。由于 cgroup 访问被拒绝，hosted 构建 CPU 仍不可用。Hosted 耗时仅作报告，完整 JAR 运行仅证明正确性，b372 也不是已接受的 a65 性能基线。本次成功不能关闭上文记录的 a65 查询延迟或构建验收失败，也不代表后续候选通过验收。检查时，691 有 13 项检查成功、两项跳过，GitHub 状态为 CLEAN/MERGEABLE。

针对后续 Attempt 065，工作流变更 `ed04353d` 在持久化 fixture 阶段明确选择 `scan::dense_prefix_tests` 和 `call_site_validity_tests`。这些新命令仍待 hosted 实际执行；上述 691 结果不覆盖它们。

### `691c7734` 的构建正确性补齐（Attempt329）

原始 a65／691 前端配对完成了基线 real64 和三项完整 JAR 检查，以及候选 real64。候选 Tika 在保存时因 `No space left on device` 失败，Hive 和 Kotlin 尚未启动。完整 JAR 辅助程序在 guest 根文件系统创建临时文件，失败后该文件系统仅剩 389 MiB。预检只检查了数据卷，遗漏了实际需要的临时文件系统容量。这是准备错误，不能据此判定产品缺陷。原始套件保持失败，候选 CPU／RSS 在套件层仍不可用；源码及全部 28 项消费产物的封存检查仍匹配。

独立的正确性补齐复用了完全相同的已封存 691 jar、guest JDK 17.0.21.1+2、原 heap guard 和 4 GiB G1。保存并迁移已完成的 327 运行后，补齐仅执行 Tika、Hive、Kotlin，使用数据卷中新的私有临时目录。三项均完成生产保存／读回及原有的 golden 计数、属性／关系／索引查询、分支定义和合成身份校验。六份实际 4 GiB JVM 正常退出收据有效，OOM 计数未增加；前后源码及全部 28 项产物检查通过，原始失败套件哈希保持不变。未重复基线或 real64，单图耗时不作为性能证据。

两份原始 real64 阶段收据分别报告 `executionValid:true`、`finished` 且无问题，边界覆盖 setup 至可用图保存及映射校验完成。独立审计从 cgroup 计数重算了 CPU。这些是保留的匹配阶段观测，不能替代一个成功套件：

| 原始 real64 阶段资源 | a65 | 691 | 变化 |
| --- | --- | --- | --- |
| CPU 秒 | 310.541382 | 355.790643 | +45.249261 秒（+14.57%）：超过 5% |
| 峰值进程 RSS 字节 | 3,996,315,648 | 4,373,872,640 | +377,556,992 字节（+9.45%）：超过 5% |

两项独立资源限制均未通过，正确性补齐不能将其变为性能通过。原始阶段墙钟时长为 239,706.877 → 279,710.818 毫秒，每端仅一次观测。这些分别对 a65 的比较不能证明相对前一候选的增量收益。Native 查询验收仍单独进行。

失败证据位于 `/private/tmp/graphite-frontend329-run/`，精简归档 SHA-256 为 `e0d657497baadf9d81eecb08cd78e4d7ae8cc6e52173446dd441e982d87ca44c`；补齐审计位于 `/private/tmp/graphite-frontend329-completion/verification.json`，归档 SHA-256 为 `0a171d14dc5dc5f25d2fdb09c7b8e024fa9574e1b1f7a99b82372ed67f3a09d4`。复用宿主预检程序时，原宿主预检／磁盘摘要的时间戳被补齐检查覆盖，并追加了一份进程快照；限制记录在 `/private/tmp/graphite-frontend329-completion/preflight-note.txt`。原始 guest 日志、失败套件、精简归档及此前进程快照均未改变。文件系统缓存及日常后台活动仍未受控；这次收据修正和临时文件系统改变均不支持性能归因。

### `7c5ac178` 的原始 64 图 native 配对

基线 a65 与候选 `7c5ac178` 使用原始 BASE64、HEAD64 输入和可信 b372 驱动。73 个查询在各自实际的 64 图范围内均得到完全一致的带类型结果。独立核验覆盖 9,218 份完整响应回执、584 个逐查询分位数、六个资源窗口、容量和 OOM。3,545 项输入封存在运行前后均通过。实测 CLI 的 SHA-256 为 `5cb8238a4a7a79fa54d0787b02a41c2662bf67d99b81a583161efed23302aafa`。后续托管提交 `d5db8258` 修改了三份文档和 Rust 工作流。产品源码相同，但规范化身份计算包含这些文件，因此两个提交的身份不同。本次测量归属 `7c5ac178`。

| 阶段 | CPU 秒，a65 → 候选 | 进程峰值 RSS 字节，a65 → 候选 |
| --- | --- | --- |
| 图注册表就绪 | 23.25 → 23.14（−0.11 秒，−0.47%） | 3,965,554,688 → 3,965,583,360（+28,672 字节，+0.0007%） |
| 首次使用 | 1.39 → 1.80（+0.41 秒，+29.50%） | 5,138,153,472 → 5,139,275,776（+1,122,304 字节，+0.022%） |
| 并发压力 | 8.11 → 7.68（−0.43 秒，−5.30%） | 5,192,253,440 → 5,194,764,288（+2,510,848 字节，+0.048%） |

**六项资源限制中五项通过。首用 CPU 和逐查询延迟未通过验收。** 每秒 100 个 tick，首用用户态由 121 增至 162，内核态均为 18。就绪耗时为 22,486.514 → 22,436.660 ms，从启动到消费完最后一个首用响应为 23,122.358 → 23,161.623 ms。

宽范围四属性查询的四并发 p50/p95 为 1.421/2.541 → 0.895/1.677 ms，单并发 p50/p95 为 0.675/0.703 → 0.549/0.594 ms。四并发 p95 增幅最大的是分组计数，85.632 → 92.490 ms（+6.859 ms），其次为笛卡儿积，2.684 → 8.863 ms（+6.179 ms）。分组计数四并发 p50 为 63.357 → 65.402 ms，单并发 p95 为 41.776 → 41.467 ms。WITH 聚合的四并发 p95 为 88.123 → 84.611 ms，关系直方图为 104.751 → 99.226 ms。73 个查询里，四并发 p50 快/慢分别为 44/29 个，p95 为 38/35 个。单并发 p50 为 30/43 个，p95 为 26/47 个。

单次累计配对无法将这些变化归因于 Attempt 065。文件系统缓存状态未受控，预检时已确认身份的常驻 supervisor 占用宿主 CPU 58.3%。构建不在本次配对范围。原始证据归档 SHA-256 为 `187218abce8df7f23b81cafacb81ba189af8135d7c3e97529b954c7676ac3e69`，独立核验位于 `/private/tmp/graphite-a65-7c5ac178-explicit-native/`。

### 065 后续 group-count 调用链诊断（未改产品）

独立诊断使用同一组封存的 a65、`7c5ac178` release 二进制、原始 BASE64/HEAD64 输入及全部 3,545 项输入封存。每侧保留原始 73 次首用和 146 次预热请求，随后按预声明执行 256 次 `shape-group-count`，并发为四，每次实际查询全部 64 图。每侧 475 份完整响应均与带类型 oracle 一致；最初 73 份原始响应的哈希也与对应正式运行相同。源码、二进制及输入的前后检查均通过。私有驱动退出码为零，相关进程已回收。没有重编译或修改产品。

仅对 256 次请求的压力窗口采样，参数为 `cpu-clock:u`、199 Hz、DWARF 栈（16,384 字节）。enable ACK 比首次发送提前 0.270/0.618 ms（基线/候选）；disable ACK 比最后一份完整响应晚 1.284/0.789 ms。2,085/2,092 个样本全部位于窗口内。两侧记录的 ELF build ID 均与封存的服务端二进制一致。丢样、限流及解除限流记录均为零。未知叶符号有 5/7 个，空栈或单帧栈为零。每个栈均包含未知的底部帧，这不代表所有栈展开失败。在已观察到的 bounded-grouping 调用者之前出现未知帧的栈仅有 1/0 个。原始栈、逐线程计数和 period 权重均已保留。

| 互斥的叶帧分类 | a65 样本数 | 7c 样本数 |
|---|---:|---:|
| SipHash write | 886 | 928 |
| HashMap entry | 344 | 365 |
| hash_one | 309 | 281 |
| PropertyValues next | 150 | 158 |
| bounded groups body | 108 | 98 |
| memcmp | 86 | 62 |
| HashMap reserve/rehash | 63 | 57 |
| 其他（含未知叶帧） | 139 | 143 |

实际调用栈将哈希及 map 操作连接到 `bounded_call_site_groups`、`grouped_call_site_property`、执行器和 `query_job`；归属依据不是线程名或执行时间重叠。2,076/2,084 个样本包含 bounded-grouping 调用者。包含 rehash 的栈计数（568/575）与其他分类重叠，不能与叶帧表相加。period 总和对应用户 CPU 的**采样估计** 10.477/10.513 秒，不是精确的进程 CPU 测量。两侧在同一分组和哈希路径上的采样工作量相近，不能据此确定正式回归的原因。

这组同质的 256 次请求改变了原始混合负载的竞争关系，采样本身也有开销。它不能替代混合负载 p50/p95 验收，也不能证明首用、CPU、RSS、构建或稳定性回归已恢复。没有依据这些样本差异选择优化。首次非 root 归档因原始 perf 文件归 root 所有而失败，部分归档已保留；随后只读的提权归档成功，没有重跑测量。证据位于 `/private/tmp/graphite-group-count-7c/`，包括 `summary.json`、原始栈和 `raw.tar.gz`（SHA-256 `f0a2af2d3c303ef5d005c42694172dd3a0732d5939b27f1f1da81df367c6d4ab`）。已审阅的私有 harness 补丁 SHA-256 为 `fdca3df3dc942e2e9ea75b0b1b26f5d8cfbd856b7f5c3b4bef3097d5cab065c6`。

### `d5db8258` 的 hosted Rust/JVM 验证

[Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46412757185) 和 [JVM CI](https://github.com/johnsonlee/graphite/actions/runs/46412756795) 均已成功完成。两者实际检出合并版本 `9727a0558dc7f974d6ceea37bf4f218465b26586`，源码树 `cff595f8f2e1a2b158a7aa660b6bf556224c04ad` 与 `d5db8258583f09e123618a132d74a36157f2cbe3` 完全一致。

后置的持久化 fixture 阶段明确提供了 `GRAPHITE_INDEX_FIXTURE`，实际执行全部五项 dense-prefix、两项 scalar-validity 和 15 项有序校验测试。这关闭了上文待确认的 hosted fixture 执行缺口；仅凭早期单元测试结果无法证明这些覆盖。Cypher 库报告 419 项测试通过，HTTP 一致性和 MCP 检查分别报告 1,042 项及 39 项通过。JVM 七个模块覆盖率合计 33,349/33,349 行，其中 webgraph 为 9,753/9,753 行。七个模块的 test/Detekt 任务和三个完整 JAR 正确性用例均完成。不从本地运行推断 hosted 模块测试数量，完整 JAR 耗时仍仅作为正确性证据。

日志、源码核对及哈希记录于 `/private/tmp/graphite-d5-ci-evidence-summary.json`。本次更新时，[benchmark 运行 46412757237](https://github.com/johnsonlee/graphite/actions/runs/46412757237) 仍在进行，尚未确认其成功或核验原始证据。Rust/JVM 成功不能证明 benchmark 完成，也不能关闭另行记录的 a65 性能验收失败。

### 首用阶段并发验证有序索引的观测

私有诊断先在 a65/BASE64、再在 `7c5ac178`/HEAD64 上以并发四重放原始 73 个首用查询。每个请求均查询全部 64 张图。每个首次验证有序索引的请求在原有取消检查点观察同图同字段是否已由其他请求验证成功，随后继续原扫描并计数实际剩余的记录读取。

| 实测版本与有序字段 | 读取模式 | 冷验证次数 | 发布时已有结果 | 在检查点观察到成功 | 首次观察时剩余的记录读取次数 |
| --- | --- | ---: | ---: | ---: | ---: |
| a65 `callee_class` | 完整记录 | 126 | 62 | 61 | 34,324 |
| 7c `callee_class` | 完整记录 | 65 | 30 | 30 | 551,405 |
| 7c `callee_class` | 记录前缀 | 67 | 38 | 11 | 260,333 |

两个版本的 `caller_class` 和 `callee_name` 均各执行 64 次验证，全部首次发布成功。a65 有 5 张图在观察到验证成功后仍有记录待读。7c 有 23 张图的 24 次观测尚有读取，合计 **811,738 次**。另有 17 次直到最终成员检查或取消检查才观察到成功，此时记录已读完。7c 的 63 次标量冷扫描中，49 次复用了已有验证结果，跳过 1,204,688 次解码，实际解码 3,746,571 次。a65 的 64 次标量扫描均读到末尾，共解码 5,051,914 次。

全部 146 份完整的带类型响应与各自正式运行的预期结果一致。全部 3,545 项输入封存及源码、二进制身份均通过前后校验。独立解析器逐图对照了事件和计数，未发现溢出或遗漏。私有补丁增加了局部计数和有容量上限的事件缓冲，每侧均在收到最后一个完整响应后才请求一次指标。这次固定顺序运行表明，有机会复用已完成的有序索引验证。观测本身可能影响调度，无法据此解释正式首用 CPU 增加的 0.41 秒或认定延迟改善。补丁、协议、`independent-audit.json` 和原始证据位于 `/private/tmp/graphite-proof-opportunity-7c/`。原始归档 SHA-256 为 `1801fe52912f48b89cd353d6a4a7affd9f22f2b6cc95f3af552b21fac6d05057`。

### `78c2364a` 的原始 64 图 native 配对

可信 b372 驱动使用原始清单运行 a65/BASE64 和 `78c2364a`/HEAD64。73 个查询均实际覆盖 64 图，两侧的带类型结果完全一致。独立核验覆盖 9,218 份完整响应回执、584 项最近秩分位数、六项资源测量、容量及前后不变的 OOM 计数。全部 3,547 项输入封存前后校验通过。每侧保留 73 个首用请求、146 个预热请求、并发四的 20 轮压力请求和 40 轮单并发请求。候选 CLI 的 SHA-256 为 `c80679997ddf44f07b27a42bc908f684d3c50eb3a05a47ebfac5c49be6a6040b`。

| 阶段 | CPU 秒，a65 → 候选 | 进程峰值 RSS 字节，a65 → 候选 |
| --- | ---: | ---: |
| 加载 | 22.49 → 25.15 (+11.827%) | 3,957,907,456 → 3,973,033,984 (+0.382%) |
| 首用 | 1.30 → 1.37 (+5.385%) | 5,135,650,816 → 5,137,293,312 (+0.032%) |
| 压力 | 8.21 → 7.38 (-10.110%) | 5,183,373,312 → 5,139,726,336 (-0.842%) |

六项资源限制中四项通过。加载 CPU 增加 2.66 秒，首用 CPU 增加 0.07 秒，均超过各自独立的 5% 上限。压力 CPU 减少 0.83 秒。注册表就绪时间从 21,343.121 增至 24,117.416 毫秒。

| 查询与并发数 | 完整响应 p50 毫秒，a65 → 候选 | 完整响应 p95 毫秒，a65 → 候选 |
| --- | ---: | ---: |
| `shape-group-count`, C4 | 65.555 → 56.732 | 87.801 → 80.305 |
| `shape-group-count`, C1 | 39.520 → 43.828 | 52.217 → 46.865 |
| `shape-with-aggregate`, C4 | 77.585 → 64.247 | 88.225 → 74.425 |
| `shape-with-aggregate`, C1 | 40.875 → 44.757 | 45.715 → 45.994 |

C4 的 p50 有 58 项变快、15 项变慢，p95 有 50 项变快、23 项变慢。C4 p95 增幅最大的查询是 `dense/global-wide-wrapped-case-insensitive-distinct`，52.883 → 59.227 毫秒（+6.345 毫秒）。C1 的 p50 有 39 项变快、34 项变慢，p95 有 36 项变快、37 项变慢。C1 p50 增幅最大的两项是 group count 和 WITH（+4.308 和 +3.882 毫秒），WITH 的 C1 p95 也增加了 0.279 毫秒。C1 p95 增幅最大的是 `dense/global-wide-callee-class`，0.678 → 1.999 毫秒（+1.321 毫秒）。

保留本轮观测到的并发分组查询和压力 CPU 收益。逐查询延迟及两项 CPU 限制仍未通过。单次累计配对无法分离 Attempt 066 的贡献。文件系统缓存状态未受控，预检时已核实的常驻 supervisor 占用宿主 CPU 81.2%，系统媒体服务占用 71.5%。构建不在本次配对范围。全部样本、原始计数和独立审计位于 `/private/tmp/graphite-a65-78c2364a-explicit-native/`。原始归档 SHA-256 为 `991cc9e4ddaf2b9d0ba3a0f33f75e826092568bfed168a980b513b5ee73a895c`。

### 已完成的 d5 hosted benchmark 审计

[Benchmark 运行 46412757237](https://github.com/johnsonlee/graphite/actions/runs/46412757237) 随后成功完成。独立检查验证了 8,898 份完整响应正文及收据（每端 4,449 份）、全部 73 项完全一致的配对带类型结果及查询身份，以及实际 64 图请求范围。每端有 69 个用例进入各 40 次的单独重复执行，共产生 2,760 份此类收据。审计从原始样本和进程计数器重算了 568 个逐查询最近秩分位数及六个 CPU/RSS 窗口。

全部七项 frontend 和八项 native 检查通过。每端完成重新执行的真实 64 图构建／保存／读回、三个完整 JAR 正确性用例，并留下七份 4 GiB 正常退出收据；OOM 计数未变。产品源码树、规范身份及全部七个可信 overlay 均与准备记录匹配：基线和 harness 为 `b372b054913f93a752481f2a2806d4464a2d5b0d`，候选为 `d5db8258583f09e123618a132d74a36157f2cbe3`，候选源码树为 `cff595f8f2e1a2b158a7aa660b6bf556224c04ad`。

独立证据位于 `/private/tmp/graphite-d5-benchmark-ci/verification.json` 和 `quantile-verification.json`；证据 artifact 的 SHA-256 为 `a7aaabf7462147fa8f56b9588bff664373a62d83961f61a09850c321f2445122`。由于 cgroup 访问被拒绝，hosted 构建 CPU 仍不可用，并非零。耗时仅作报告，完整 JAR 运行仅提供正确性证据。这些 d5 结果不覆盖后续 `78c2364a` 候选，也不替代另行要求的 a65 性能验收。

### `63804ae2` 的原始 64 图 native 配对

可信 b372 驱动使用原始清单运行 a65/BASE64 和 `63804ae2`/HEAD64。73 个查询均实际覆盖 64 图，两侧的带类型结果完全一致。独立核验覆盖 9,218 份完整响应回执、584 项最近秩分位数、六项资源测量、容量及前后不变的 OOM 计数。全部 3,549 项输入封存前后校验通过。每侧保留 73 个首用请求、146 个预热请求、并发四的 20 轮压力请求和 40 轮单并发请求。候选 CLI 的 SHA-256 为 `309a22988394c0dd93d7aa86a9d4bd23238cd3342741f50ddf941f3d10f2fa82`。

| 阶段 | CPU 秒，a65 → 候选 | 进程峰值 RSS 字节，a65 → 候选 |
| --- | ---: | ---: |
| 加载 | 21.46 → 22.04 (+2.703%) | 3,967,639,552 → 3,976,052,736 (+0.212%) |
| 首用 | 1.24 → 1.32 (+6.452%) | 5,140,393,984 → 5,139,722,240 (-0.013%) |
| 压力 | 8.16 → 7.30 (-10.539%) | 5,185,327,104 → 5,138,550,784 (-0.902%) |

六项资源限制中五项通过。首用 CPU 增加 0.08 秒，用户态从 117 增至 125 tick，两侧系统态均为 7 tick（每秒 100 tick）。增幅 6.452%，超过 5% 上限。注册表就绪时间从 20,432.533 增至 21,176.378 毫秒。

| 查询与并发数 | 完整响应 p50 毫秒，a65 → 候选 | 完整响应 p95 毫秒，a65 → 候选 |
| --- | ---: | ---: |
| `shape-group-count`, C4 | 69.856 → 54.514 | 100.403 → 77.628 |
| `shape-group-count`, C1 | 39.363 → 43.162 | 43.313 → 43.667 |
| `shape-with-aggregate`, C4 | 66.570 → 62.016 | 83.417 → 81.151 |
| `shape-with-aggregate`, C1 | 42.244 → 44.441 | 50.458 → 46.703 |

C4 的 p50 有 53 项变快、20 项变慢，p95 有 45 项变快、28 项变慢。C4 p95 增幅最大的两项是 `shape-all-nodes`（3.464 → 10.294 毫秒，+6.830）和 `shape-cartesian`（3.348 → 8.651 毫秒，+5.303）。C1 的 p50 有 38 项变快、35 项变慢，p95 有 37 项变快、36 项变慢。group count 的两项 C1 分位数均变慢（+3.800/+0.355 毫秒），WITH 的 C1 p50 增加 2.197 毫秒。

保留本轮观测到的 C4 分组查询、WITH 和压力 CPU 结果。首用 CPU 及逐查询延迟仍未通过。单次累计配对无法把耗时变化归因于 Attempt 067。文件系统缓存状态未受控，宿主预检将一项长期空闲服务记录为例外。构建不在本次配对范围。全部样本、原始计数及审计位于 `/private/tmp/graphite-a65-63804ae2-explicit-native/`。原始归档 SHA-256 为 `5536204b5a6f2d55c4e3925c1c2e7db290e1356fe7ae26d98fc66102014db470`。

### 已完成的 78c hosted benchmark 审计

历史版本的 [78c benchmark](https://github.com/johnsonlee/graphite/actions/runs/46418616428) 已通过。独立检查验证了 8,898 份完整响应正文及收据、全部 73 项完全一致的配对带类型结果及查询身份、实际 64 图范围、568 个最近秩分位数及六个 CPU/RSS 窗口。每端有 4,449 份收据，包括 69 个用例的 2,760 次单独重复执行。全部七项 frontend 和八项 native 检查通过；每端完成三个完整 JAR 正确性用例，并留下七份 4 GiB 正常退出收据，OOM 计数未变。

基线和可信 harness 为 `b372b054913f93a752481f2a2806d4464a2d5b0d`；产品候选为 `78c2364a231713724c71d93f404f2d95f7e4018a`，源码树为 `32887ddcc288481abb63e901a63d72ed4cc25deb`。规范产品身份及全部七个 overlay 均与准备记录一致。证据位于 `/private/tmp/graphite-78c-benchmark-ci/verification.json` 和 `quantile-verification.json`；artifact 的 SHA-256 为 `7df90344faf6625746d6b978938d2c05538858fd2b68a0958977810e08eaa24c`。

由于 cgroup 权限限制，hosted 构建 CPU 仍不可用。耗时仍仅作报告，完整 JAR 观测仅证明正确性，本次对 b372 的比较不替代 a65 性能验收。这些结果属于历史 78c，不属于 #238 随后发布的 `9a0ef380` head；此处不声称该新版本已通过 CI 或验收。

### `9a0ef380` 的原始 64 图 native 配对

可信 b372 驱动使用原始清单运行 a65/BASE64 和 `9a0ef380`/HEAD64。73 个查询均实际覆盖 64 图，两侧的带类型结果完全一致。独立核验覆盖 9,218 份完整响应回执、584 项最近秩分位数、六项资源测量、容量及前后不变的 OOM 计数。全部 3,551 项输入封存前后校验通过。每侧保留 73 个首用请求、146 个预热请求、并发四的 20 轮压力请求和 40 轮单并发请求。候选 CLI 的 SHA-256 为 `0d2629b728febfa02ddeb8bac9b2e47e9832de391ec4cadd1f62b9e487eab57c`。

| 阶段 | CPU 秒，a65 → 候选 | 进程峰值 RSS 字节，a65 → 候选 |
| --- | ---: | ---: |
| 加载 | 22.73 → 26.46 (+16.410%) | 3,957,264,384 → 3,974,189,056 (+0.428%) |
| 首用 | 1.74 → 1.59 (-8.621%) | 5,133,250,560 → 5,139,206,144 (+0.116%) |
| 压力 | 8.90 → 7.38 (-17.079%) | 5,176,926,208 → 5,138,522,112 (-0.742%) |

六项资源限制中五项通过。加载 CPU 增加 3.73 秒（用户态增加 0.76 秒，系统态增加 2.97 秒），超过 5% 上限。注册表就绪时间从 21,751.743 增至 25,521.925 毫秒。首用 CPU 减少 0.15 秒，压力 CPU 减少 1.52 秒。

| 查询与并发数 | 完整响应 p50 毫秒，a65 → 候选 | 完整响应 p95 毫秒，a65 → 候选 |
| --- | ---: | ---: |
| `shape-group-count`, C4 | 65.693 → 56.650 | 106.385 → 77.141 |
| `shape-group-count`, C1 | 46.722 → 39.254 | 78.470 → 42.439 |
| `shape-with-aggregate`, C4 | 85.750 → 57.993 | 108.829 → 67.247 |
| `shape-with-aggregate`, C1 | 44.535 → 40.501 | 51.153 → 42.775 |

C4 的 p50 有 33 项变快、40 项变慢，p95 有 47 项变快、26 项变慢。C4 p95 增幅最大的两项是 `schema-relationship-histogram`（66.048 → 99.503 毫秒，+33.455）和 `shape-traverse-filtered`（25.236 → 31.200 毫秒，+5.964）。C1 的 p50 有 50 项变快、23 项变慢，p95 有 51 项变快、22 项变慢。C1 p95 增幅最大的是 `dense/global-wide-wrapped-case-insensitive-distinct`（2.754 → 3.004 毫秒，+0.250）。

保留实测的分组查询、首用 CPU 和压力 CPU 收益。加载 CPU 及逐查询延迟仍未通过。单次累计配对无法分离 Attempt 068 的贡献，也无法确定直方图尾延迟增加的原因。文件系统缓存状态未受控，宿主预检记录到虚拟化进程占用 CPU 55.4% 及一项长期空闲服务。构建不在本次配对范围。全部样本、原始计数及审计位于 `/private/tmp/graphite-a65-9a0ef380-explicit-native/`。原始归档 SHA-256 为 `52a0a942353362fc5811b8d778c015a58ea93d715961f45a030d7550e4493669`。

### `26b87f7a` 的原始 64 图 native 配对

可信 b372 驱动使用原始清单运行 a65/BASE64 和 `26b87f7a`/HEAD64。73 个查询均实际覆盖 64 图，两侧的带类型结果完全一致。独立核验覆盖 9,218 份完整响应回执、584 项最近秩分位数、六项资源测量、容量及前后不变的 OOM 计数。全部 3,553 项输入封存前后校验通过。每侧保留 73 个首用请求、146 个预热请求、并发四的 20 轮压力请求和 40 轮单并发请求。候选 CLI 的 SHA-256 为 `0a1e302523e9f73b3c2b8fb0d745543f88e297b6674a006a39df67b9bca2765e`。

| 阶段 | CPU 秒，a65 → 候选 | 进程峰值 RSS 字节，a65 → 候选 |
| --- | ---: | ---: |
| 加载 | 23.63 → 23.99 (+1.523%) | 3,959,631,872 → 3,982,008,320 (+0.565%) |
| 首用 | 1.47 → 1.65 (+12.245%) | 5,135,548,416 → 5,123,473,408 (-0.235%) |
| 压力 | 8.31 → 7.42 (-10.710%) | 5,191,942,144 → 5,134,548,992 (-1.105%) |

六项资源限制中五项通过。加载 CPU 增加 0.36 秒（用户态增加 0.35 秒，系统态增加 0.01 秒），注册表就绪时间从 22,520.528 增至 22,995.072 毫秒。首用 CPU 增加 0.18 秒（用户态增加 17 tick，系统态增加 1 tick），超过 5% 上限。压力 CPU 减少 0.89 秒。

| 查询与并发数 | 完整响应 p50 毫秒，a65 → 候选 | 完整响应 p95 毫秒，a65 → 候选 |
| --- | ---: | ---: |
| `shape-group-count`, C4 | 69.224 → 62.881 | 99.190 → 77.810 |
| `shape-group-count`, C1 | 42.340 → 39.585 | 48.307 → 40.875 |
| `shape-with-aggregate`, C4 | 76.504 → 58.973 | 90.055 → 67.083 |
| `shape-with-aggregate`, C1 | 43.809 → 41.181 | 47.544 → 43.254 |
| `schema-relationship-histogram`, C4 | 52.503 → 50.889 | 102.212 → 96.960 |
| `schema-relationship-histogram`, C1 | 35.224 → 33.242 | 38.861 → 36.075 |

C4 的 p50 有 34 项变快、39 项变慢，p95 有 35 项变快、38 项变慢。C4 p95 增幅最大的两项是 `dense/global-wide-wrapped-case-insensitive-distinct`（13.429 → 47.211 毫秒，+33.782）和 `targeted/global-wide-class-pair`（16.209 → 22.424 毫秒，+6.216）。C1 的 p50 有 32 项变快、41 项变慢，p95 有 40 项变快、33 项变慢。73 项查询中，20 项在 C4 的两个分位数均通过，29 项在 C1 的两个分位数均通过，12 项在四个分位数均通过。`query-verdict.csv` 保留每项查询及每个分位数的结果。

本轮累计配对通过了加载的两项资源限制，压力 CPU 和分组延迟也下降。首用 CPU 及逐查询延迟仍未通过。单次 a65 对照无法分离增大指纹读取缓冲区的贡献。文件系统缓存状态未受控，宿主预检记录到已核实的常驻 supervisor 占用 CPU 91.9%，虚拟化进程占用 52.9%。构建不在本次配对范围。全部样本、原始计数及审计位于 `/private/tmp/graphite-a65-26b87f7a-explicit-native/`。原始归档 SHA-256 为 `136943c2d547169bce7168caf7c235715e79c40b5a0c07a3a17fc096f7252aa3`。

### 9a Linux Apple 工具链准备失败与待验证修复

`9a0ef380` 的 Linux Apple 作业在[第一次](https://github.com/johnsonlee/graphite/actions/runs/46424408062/attempts/1)和[第二次](https://github.com/johnsonlee/graphite/actions/runs/46424408062/attempts/2)均失败，尚未开始 Java/Swift 准备或产品编译。官方 Ubuntu HTTP 软件源无法连接；`apt-get update` 报警后继续，安装阶段随后报告软件包不可用。两次运行均不能证明 Linux Apple 正确性。macOS 作业通过，依赖它们的 Xcode 图作业被跳过。原始日志保留在 `/private/tmp/graphite-9a-apple-ci/failed-job.log` 和 `failed-job-attempt2.log`。

提交 `65536f49` 只把官方 Ubuntu 软件源地址改为 HTTPS，保留 suites、components 和签名配置，使索引错误直接导致步骤失败，并增加三次有界下载重试。Shell 语法及离线软件源改写、错误传播检查通过（`/private/tmp/graphite-apple-bootstrap-fix/receipt.json`）。该修复尚未实际验证容器的 APT HTTPS 信任及网络路径，仍需托管 CI 成功执行。其余健康运行的工作流继续保留，不以仅文档推送触发重启。

### 已完成的 9a Rust 与 JVM CI 证据

[Rust 运行 46424407987](https://github.com/johnsonlee/graphite/actions/runs/46424407987) 与 [JVM 运行 46424407785](https://github.com/johnsonlee/graphite/actions/runs/46424407785) 在 `9a0ef380b67d6cd3db4e276fb2443c5e6fd727d6` 上通过。实际检出的是 merge `58cf68067ba8aaf979118c89772416e834357940`；其 tree `60c87e7f64ee1bc90a2a26dc28effd7c5566c142` 与产品 head tree 相同。Rust 执行了 423 项 Cypher 和 231 项 storage 库测试。后续设置了 `GRAPHITE_INDEX_FIXTURE` 的持久化 fixture 阶段实际执行了 18 项 ordered certificate、2 项 scalar validity、5 项 dense prefix 和 10 项 bounded group 测试。该阶段还显式选中并通过 `ordered_handoff_preserves_direct_and_inherited_work_budget_checkpoints`：它单独验证 proof 复用的预算行为，不等同于已有的 bounded group 预算测试。

HTTP 差分检查通过 1,042 项，保留已说明的排除项：20 行使用基线内部的 `single` graphId 占位符；MCP 在三个图上通过 39 项检查。JVM coverage gate 报告七个模块共 33,349/33,349 行：core 4,305；cypher 6,792；explore 5,504；ir 239；query 436；sootup 6,320；webgraph 9,753。这些数字来自实际执行的覆盖率门禁，不是推算的测试数量。完整日志、哈希与来源核验保存在 `/private/tmp/graphite-9a-ci-evidence-summary.json`。

这些证据属于历史 9a，不覆盖后续提交。截至本次更新，benchmark 运行 `46424407811` 仍在进行，上述 Linux Apple 失败也尚未由 hosted 执行证明修复。Rust/JVM 成功不代表全部 CI 或 a65 性能验收通过。本次审计没有重跑健康任务。

### 预热后 wrapped DISTINCT 查询的实际工作量

a65 和 `26b87f7a` 的私有诊断版本分别在 BASE64 和 HEAD64 上，以并发四运行原有 73 个首用请求和 146 个预热请求，随后在无其他查询并发时，分别运行一次覆盖全部 64 图的 `dense/global-wide-wrapped-case-insensitive-distinct`。计数仅覆盖相同查询第四次出现时的请求（trace 219），前三次均保留完整响应校验。

两端的实测工作量相同。第一遍只观测到 `fixture-android-00` 上的一条 CallSite 流。第一次填充筛选了 65,536 个候选 ID，得到 15,702 个命中。向 DISTINCT 交付 262 个命中后，已找到含 `LIMIT 200` 额外探测行的 201 个唯一元组，查询随即停止，此时流尚未耗尽。**已有 15,440 个筛出的命中未交付。** 计数未记录第 262 个命中在原始输入中的位置，无法用 65,536 减 262 得到可省的读取量。该遍未观测到其余 63 张图的准备事件。基线的初始请求大小为 256，没有 dense 模式标记。候选的初始请求大小为 65,536，启用了 dense 模式，未启用小前缀模式，在确定大小后观测到标量验证已成功。两端实际都筛选了 65,536 个候选。

第二遍使用 23 个调用方类名值为所选 201 个元组补齐来源。它遍历全部 64 个来源，其中 62 个明确为空。两条非空流均耗尽，分别读取 `fixture-android-00` 的 873 条和 `fixture-tika-00` 的 12 条。全部 885 条均完成投影，274 条匹配所选元组。第一遍提前停止的工作量与第二遍完整补齐来源的工作量分别计数。

全部 440 份完整的带类型响应与对应正式运行的预期结果一致。全部 3,553 项原始输入封存及私有源码、二进制和驱动身份均通过前后校验。每侧恰有一份完整轨迹，无溢出，离线解码复现了逐来源计数。这次预热后的观测确认两端均有已执行而未消费的筛选结果，无法据此解释 C4 尾延迟、首用 CPU，或断定后续优化的耗时收益。补丁、逐来源计数及原始归档位于 `/private/tmp/graphite-distinct-workcount-26b/`。原始归档 SHA-256 为 `fcbcbbd880703123d193f38cef2675e601c91ba74a22cd5ca90d61e7ad32d147`。

### 已完成的 9a hosted benchmark 审计

[运行 46424407811](https://github.com/johnsonlee/graphite/actions/runs/46424407811) 已成功完成，历史 head 为 `9a0ef380b67d6cd3db4e276fb2443c5e6fd727d6`，tree 为 `60c87e7f64ee1bc90a2a26dc28effd7c5566c142`，基线与可信 harness 均为 `b372b054913f93a752481f2a2806d4464a2d5b0d`。独立核验确认 canonical identity 和全部七项 overlay 匹配，检查了 8,858 个完整响应 receipt、实际 64 图 scope 上的 73 对精确结果，重算了 566 项 nearest-rank 分位数，并核验六个资源窗口。isolated 采样覆盖基线 68 个、候选 69 个 case，每个 40 次；两臂各保留 73 个 first-use、146 个 warmup、1,460 个 pressure 和十个 capacity receipt。

七项 frontend 与八项 native 检查全部通过。每臂保留七个正常结束的 4 GiB heap receipt 和三项相同的 whole-JAR 正确性结果；OOM 计数未变。证据位于 `/private/tmp/graphite-9a-benchmark-ci/verification.json` 和 `quantile-verification.json`。原始 artifact SHA-256 为 `9e7cb3e1b19dd29514cabe3df1efce15cd671cf43e56ae540085a80138823d07`；workflow 日志 SHA-256 为 `99b0f0856425bea12d1902dd03d0e68d4f7011f14ed6234d9e9a0f025f7eda84`。hosted 构建 CPU 仍不可用，不是零。时间数据仅 report-only；whole-JAR 观察仅用于正确性。本历史结果不覆盖后续 `9f61056d` head（本次更新时其 CI 仍在运行），不建立 a65 性能验收，也不关闭另行记录的 P5 损坏数据缺陷。

### 9f61056d 的 hosted Apple 引导验证

[Run 46433352996](https://github.com/johnsonlee/graphite/actions/runs/46433352996) 在 `9f61056d162c21d67abe7f5711f14068449400db` 上成功完成，包含 Linux Apple、macOS Apple 和下游 Xcode graph job。原始日志确认从官方 Ubuntu HTTPS 地址获取软件包、成功编译产品，以及 AcmeApp 导入/查询消费端执行。这验证了 `65536f49` 离线检查无法证明的信任与网络路径；此前两次失败仍保留为历史失败。日志保存在 `/private/tmp/graphite-9f-ci-evidence/apple.log`，SHA-256 为 `1cb0887f5e091092fd5ff53c56a0abde11b6a587ef7dfcbea24b30191042cc5d`。此结果不覆盖后续尚未提交的 P5 修正，也不构成性能验收。

### P5 受检查节点存储基础

受检查节点的存储基础通过了五项定向完整性测试、全部 237 项 storage library 测试和 all-target Clippy。定向检查覆盖 legacy 别名/count 解释、大值与 literal 回退、精确帧边界损坏/字符串/引用错误、选中类型域的索引完整性，以及取消后重试。这仅验证 storage；Cypher、HTTP 和 JVM 接入仍未验证。首次 Clippy 因两处固定宽度 chunk 迭代写法失败，记录予以保留；最终代码改用 `as_chunks::<8>()`。主代理独立核对了全部十一项最终源码 hash、六项证据 hash，并检查了 `/private/tmp/graphite-p5-storage/receipt.json` 和 `check.log` 中的测试结果；日志 SHA-256 为 `8d8581e6557a543e593b2c3506af8c390ec14da48ac877e78bf77a5d59d77067`。三十项 fixture 封存在验证前后保持一致。本轮没有性能运行，也不声称性能验收通过。

### 已发布 9f61056d 的 benchmark 正确性核验

[Run 46433352989](https://github.com/johnsonlee/graphite/actions/runs/46433352989) 及其 regression gate 已成功完成。独立核验将 8,978 份完整响应与 receipt 对照，检查了实际覆盖 64 张图的全部 73 对精确 base/head 查询、572 个 nearest-rank 分位数和六个资源窗口。每臂还检查了七份正常退出的 4 GiB heap receipt 和三项相同的 whole-JAR 正确性记录，OOM 计数未变。原始证据 artifact `15389046324` 与 GitHub digest `07f1e005bca939a76be81908c98a47268f7bd5040ded2cc51221e536b65db881` 一致；核验保存在 `/private/tmp/graphite-9f-benchmark-ci/verification.json`。本次核验还独立核对了两臂的 Git 源码树、规范化产品身份、每臂七项可信 overlay 及 fixture 身份。归档不包含实际消费的二进制字节，无法独立重新计算其 hash。hosted 比较使用目标分支基线 `b372b054`，并非已接受的回归前基线 `a65c8cb6`；时间数据仍仅供报告，whole-JAR 运行仅用于正确性。本证据覆盖已发布的 `9f61056d`，不覆盖后续正在进行的 P5 修改。

### JVM P5 定向接入证据

`/private/tmp/graphite-jvm-node-read-review/source-v3.json` 封存的 29 文件 JVM 快照在 4 GiB 下通过七项 webgraph 测试和三项真实 HTTP 测试，无失败或跳过。core、Cypher、webgraph 和 Explore 生产代码编译通过。测试覆盖精确记录边界、别名与缺失查找、过滤/count/LIMIT 之前的损坏记录和悬空关系、500/422 的区分、有效标量值 42，以及取消/重试。手工 wire 测试检查了深层值的迭代解码。实际 2,048 层嵌套值完成保存 → eager 重开 → 重存 → mapped 重开，准确保留叶子类型、兄弟顺序、重复子列表、空字符串及 null。主代理独立检查了两份 XML、全部 29 项快照 hash 和已完成日志 hash `8db3c5e35f75d9af624337a201bc5ae4e6c9b71e576426b6cbfb2e78b5cfd836`；回执为同目录下的 `focused-receipt.json`。这是定向正确性证据，不是完整模块套件或性能验收。随后新增的直接 writer 循环/共享列表测试不在本次运行覆盖范围内，仍待验证。

### JVM P5 full-v4：保留未通过的验收结果

首次四模块运行完成 2,849 项测试：core 586 项和 Cypher 1,442 项通过；webgraph 的 549 项中有 12 项失败，Explore 的 272 项中有两项失败。八项定向存储用例和三项定向 HTTP 用例均通过，但不能据此证明兼容性。完整套件暴露了新增准入工作耗尽既有查询预算、以及拒绝合法重复 ID occurrence 语义的问题。另外两项历史损坏字段预期需要显式兼容性评审，不能统一改断言处理。三个模块未通过 Detekt。新生成的覆盖率报告为 core 4,305/4,307、Cypher 6,800/6,841 行；旧的 webgraph 或缺失的 Explore 报告不构成覆盖证据。主代理根据 `/private/tmp/graphite-jvm-node-read-review/full-v4/audit.json` 独立核对了每份 XML 的 hash 及测试/失败总数。原失败运行予以保留；后续源码修正须通过各自检查后才可认定有效。

### JVM v5.1 定向恢复，完整验收仍待完成

冻结的 v5.1 运行通过了 core 1 项、webgraph 42 项和 Explore 13 项用例。主代理逐项将成功结果与 XML 对照，确认 v4 失败的全部 14 个用例名均出现在通过结果中。原有预算、取消、重复 ID 和投影断言保持不变。两项直接 materializer 断言有意仅将异常类型从 `IndexOutOfBoundsException` 改为 `GraphIntegrityException`；周围的 raw projection 与 ID 谓词行为仍通过。这是显式的损坏输入错误分类修正，并未移除检查。新增 Cypher 契约类因四处 nullable 泛型断言而测试编译失败；修正已准备但未运行。因此整次运行仍以失败退出，不构成完整套件或覆盖率验收。证据为 `/private/tmp/graphite-jvm-node-read-review/focus-v5.1/verified.json` 及保留的 XML/日志，绑定清单 SHA-256 `033264380df662bd5e580a447f33e7e62ba4b9003d84a47ddfaed8968b1c2b8c`。后续校验缓存及 OpenAPI 修改不在该快照范围内。

### JVM v6/v6.1 定向契约验证

冻结的 v6 通过 core 1 项、webgraph 44 项和 Explore 14 项用例，包含生成/捕获 OpenAPI 契约比对。唯一失败用例是新增 Cypher 测试，误以为两个候选上的 LIMIT 0 只消耗一个旧工作单位。未修改的 delegate 基线实际恰好消耗两个；修正后的测试明确断言该计数、空结果及完整 diagnostics 相等。v6.1 成功重跑整个七用例 Cypher 类。主代理独立核对保留的 XML：13 个预期类、66 个不同用例均通过且无跳过，并对照源码清单确认 v6→v6.1 唯一修改为该测试文件。这是两个快照的定向证据组合；v6 本身仍保留为失败运行。证据位于 `/private/tmp/graphite-jvm-node-read-review/focus-v6/verified.json` 和 `focus-v6.1/verified.json`。完整四模块测试、Detekt 和完整覆盖率仍须通过。

### JVM full-v6.1：测试通过，静态检查和覆盖率门禁未通过

完整四模块运行的 2,862 项测试全部通过，无失败或跳过：core 587 项、Cypher 1,449 项、webgraph 552 项、Explore 274 项。主代理核对了保留的 291 份测试 XML。core 和 Cypher 达到完整行覆盖（分别为 4,307 和 6,870 行）；webgraph 缺四行，Explore 缺两行。Detekt 仍报告 Cypher 一项、webgraph 两项、Explore 六项问题，因此整次运行以失败退出。后续修正移除未使用的默认实现，测试真实的无效索引及直接节点 HTTP 错误路径，并修复静态检查问题，没有添加抑制或放宽门禁。这些修正的验证独立于本次结果。证据：`/private/tmp/graphite-jvm-node-read-review/full-v6.1/verified.json`。这仅是正确性证据；多图性能验收仍待完成。

### JVM full-v7：完整测试与覆盖率恢复

下一份冻结快照通过全部 2,863 项测试（core 587、Cypher 1,449、webgraph 553、Explore 274），无失败或跳过。四模块行覆盖率均达到 100%：分别为 4,307 / 6,871 / 10,121 / 5,534 行。未变化的 core 覆盖率报告复用既有结果，另外三个重新生成。主代理独立核对测试 XML 总数、全部 294 项归档文件 hash 和三份重新生成的覆盖率计数。三个模块通过 Detekt；Explore 仍有一项 OpenAPI 长行问题，因此原运行整体仍为失败。后续保持表达式不变的拆行修正仍须通过局部静态检查及契约检查。证据：`/private/tmp/graphite-jvm-node-read-review/full-v7/receipt.json`，源码清单 SHA-256 `7325f0b1e45f3ce61c5afafe1efe44be6332932d61a1362bb7548808925b8885`。Rust 完整验证及代表性多图性能验收是独立的待完成要求。

### JVM v7.1：剩余本地静态检查及 API 契约检查通过

相较 full-v7，唯一源码变化是 `OpenApiSpecBuilder.kt` 中保持表达式不变的拆行。Explore Detekt 及精确选中的 OpenAPI 契约测试均通过；后者比对六项共有 Cypher 操作的请求及 429 契约。这是 full-v7 完整测试/覆盖率证据与 v7.1 局部检查的组合，不表示再次运行了完整套件。42 文件源码清单为 `edf8815e2fc71e88da82795b36e372e05ea5551804fb8a22f5942dff82eaa03a`；回执为 `/private/tmp/graphite-jvm-node-read-review/closure-v7.1/receipt.json`。该快照的 JVM 本地正确性、行覆盖率及静态检查门禁现已满足。Rust 正确性、最终提交发布后的 CI 及累计性能验收仍是独立要求。

### Rust P5：修复 occurrence 测试夹具后的本地验证

保留的首次查询运行通过 430 项、失败六项；后续通过结果不会抹除这些失败。修正将有意损坏的原始清单与合法重建子集分开，移除残留 sidecar，并保留精确的顺序、重复次数及图来源归属断言。最终冻结运行通过全部 436 项 Cypher 测试、173 项 Explore 测试、143 项 CLI 单元测试和 37 项实际执行的 CLI 集成测试，以及 storage/Cypher/Explore/CLI 的 all-target Clippy。四个受影响测试模块的 31 项定向用例也通过。未改变的 storage 快照复用 248 项测试及 Clippy 证据。另有一项 CLI 集成测试因未设置 `GRAPHITE_SOOTUP_FACT_FIXTURE` 而提前返回并报告成功；不将其计入实际验证，仍需真实 producer 交接。

主代理核对了最终源码清单、归档和日志 hash，并将全部 78 项代码/测试/生成器变更与 Rust/JVM 组合源码封存清单逐件匹配。Rust 证据为 `/private/tmp/graphite-p5-query-repair6/receipt.json`，源码清单 SHA-256 为 `8f99b7e75ba629a275f1f7213ead47ae7b5d0009dca33948512f0a7ceb06c5a3`，日志 SHA-256 为 `dc62428efb5a5c660d30aa090c2fd00a343b3cd7f3dac5565235e97379c28eb3`。运行前后均核对了 30 项 fixture 封存信息。这些本地门禁不能证明整个产品的跨语言验收、最终提交的 hosted CI 或代表性多图性能恢复。

### 实际 JVM producer 到 Rust CLI 交接

此前未实际执行的 producer 集成现已通过，输入为新生成的 JVM 图。`ProducerSchemaBuildTest.nativeAndUnfamiliarFamiliesSurviveActualBuildAndBothBuilders` 在当前封存 JVM 源码上实际运行，覆盖生产 SootUp 建图及扩展 service 加载。随后，既有 Rust 集成测试可执行文件通过真实 CLI 消费其 31 个封存文件，验证陌生的 `VisibleClass`、其 context 引用、类 descriptor 及两个重载方法头。运行前后，31 项 fixture 和 39 项 Rust 源码封存信息全部一致；没有将跳过测试或替代 fixture 算作验证。producer 证据为 `/private/tmp/graphite-jvm-node-read-review/producer-v7.1/receipt.json`；consumer 证据为 `/private/tmp/graphite-p5-jvm-consumer/receipt.json`，日志 SHA-256 为 `1d048de6e8746d77d65ff1712d28b434ff7a1239a3854f1155d844dc329ed3f7`。这关闭了该项提前返回的验证缺口，不代表整个产品或性能验收完成。

### 294f real64：完整性预算导致可用性失败

精确的 `294f301f` release 通过保留的有效/损坏 300-CallSite fixture 上的 14 项 HTTP 检查：有效响应与原 typed JSON 相同，六条普通 Cypher 查询以 `500 cypher_integrity_failed` 拒绝损坏记录，严格 facts 返回 `500 facts_integrity_failed`，没有部分成功结果。release 准备最初因旧脚本假定 Cargo 缓存中只有一份二进制 fingerprint 而停止；失败已保留，随后通过设备/inode 将已构建 ELF 唯一匹配到其带 hash 的产物，再完成封存。修正之前没有进行测量。

随后与 a65 配对的 real64 运行，在候选首组四个并发请求中发生可用性失败。每个请求实际选择同一组 64 张图，在 a65 上均成功返回零行。候选的 `zero/global-wide-four-properties`、`zero/global-wide-name-pair` 和 `zero/global-wide-caller-class` 返回完整 HTTP 429，错误为 `cypher_integrity_budget_exceeded`，触及未改变的 100,000,000 次 checkpoint 上限。`zero/global-wide-class-pair` 在完整响应到达前断开；这是传输失败，不是第四个已观察到的 429。协议随即停止，没有候选 warmup、pressure、isolated 或 capacity 结果。全部 4,609 份基线响应及四次候选请求均已保留。候选资源窗口标为无效，不能据此评定查询延迟或资源恢复。cgroup OOM 计数保持为零。该结果不能成为提高上限或削弱必需域校验的理由。

证据：`/private/tmp/graphite-a65-294f301f-explicit-native/failure-audit.json`；原始归档 SHA-256 为 `73a0ec56249170c67055c864b5e5b0a6efb381c3cd40f7f0e1fa6d0467036a83`。输入清单包含 19,438,099 个物理节点和 5,051,914 个 CallSite。源码检查发现引用目标的重复 framing 可消除，但失败回执没有将 checkpoint 次数归因到具体循环或图位置；不能由该源码检查推导性能因果结论。

### 下游 CI 错误分类与 fixture 选择修正

Hosted `294f301f` 的 TCK 编译及两个 Rust 平台检查因 probe 对 `CypherError` 的穷举匹配漏掉三个新变体而停止。修正后的 probe 明确报告完整性、不支持的数据及完整性预算错误，不伪造标准 TCK 诊断。在冻结的 `294f301f` 上仅加入该文件后，13 项测试及包级 all-target Clippy 通过；主代理核对了源码及 `/private/tmp/graphite-294f-tck-fix/receipt.json` 中八项证据 hash。这不表示官方场景全集已经运行。最初的离线依赖缓存缺失和 hosted 失败日志均予以保留。

Rust workflow 的真实 fixture 阶段现改为一次运行完整 Cypher library，替代十二次分散选择。这会实际执行已修复、但在最初不带 fixture 的单元测试阶段提前返回的模块。既有 storage/CLI/Explore 及前置类型 fixture 检查保留。YAML 和 shell 语法检查通过；同等的完整 library 命令已在本地实际通过全部 436 项测试，但 workflow 修改本身仍待 hosted 执行。

### 294f hosted 结果及反馈缺口

已发布的 `294f301f` JVM、Apple 和 JavaScript workflow 均成功结束。Rust/TCK 在此前已定位的错误穷举匹配处失败。Hosted benchmark 完成了两臂前端的 real64、Tika/Hive/Kotlin 正确性/读回及 4 GiB 门禁，随后在候选原生执行中失败。针对性检查原始 artifact 确认两份完整响应为 100,000,000 次检查上限下的 `cypher_integrity_budget_exceeded`；另两个请求在运行中止期间断开，后续容量验证没有执行。这与本地观察到的可用性阻断相同，不表示性能恢复。证据：`/private/tmp/graphite-294f-ci/benchmark-failure-summary.json`；原始 artifact SHA-256 为 `3465c3629b56380637ce7e5b1a2162dbb06d2c2adea3311380917fc96d018220`。该针对性失败诊断不是完整原始证据正确性审计。

在 30 分钟反馈节点，job 仍在运行，REST 日志接口返回 404，实时浏览器日志只显示四行构建准备信息。子任务日志被重定向到文件，要到最后上传 artifact 才可见。下一版 workflow 增加有界观察进程，仅跟踪两份固定 JMH stdout 文件，按 arm 转发真实 benchmark/语料阶段标记。不改变可信测量控制器，也不增加探活请求。其少量轮询/IO 开销意味着 hosted 时间数据仍仅供报告。原有运行始终保留。

### 09836165 hosted TCK 与观察器验证

Cypher TCK workflow [46464022462](https://github.com/johnsonlee/graphite/actions/runs/46464022462) 已在 `09836165` 上成功结束，关闭了该版本此前的 probe 编译阻断。这项 hosted 结果补充了本地 13 项 probe 测试证据，但不证明原生 real64 可用性或性能。新增观察器 smoke 步骤及其完整 harness job [142007647030](https://github.com/johnsonlee/graphite/actions/runs/46464022667/job/142007647030) 也已通过。完整 Rust workflow [46464022574](https://github.com/johnsonlee/graphite/actions/runs/46464022574) 随后通过，包括真实 fixture 的完整 Cypher library 和互操作阶段。JVM workflow [46464022291](https://github.com/johnsonlee/graphite/actions/runs/46464022291) 也已通过。最新检查时，配对 benchmark 仍在运行，不将这项未完成检查视为成功。保留正在执行的 workflow，不因这次证据更新而重新启动。

2026-11-30 16:58 UTC 检查 benchmark job `142008361488` 的实时日志，已显示基线端 real64、完整 Tika 和完整 Hive 的实际 benchmark 标记。这证明观察器在 hosted 运行中确实转发了前端阶段，不仅通过了模拟 workflow smoke。标记只表示进入对应阶段，不代表正确性通过或性能验收；当时尚无可见的候选原生阶段结果。

### 09836165 hosted 可用性失败

已结束的 benchmark [46464022667](https://github.com/johnsonlee/graphite/actions/runs/46464022667) 失败。主代理独立读取了候选四份收据及响应体：两个完整 HTTP 429 响应含 `cypher_integrity_budget_exceeded` 与 `maxIntegrityChecks: 100000000`；另两个 HTTP 状态未知、响应不完整且响应体为零字节。对应基线请求返回 HTTP 200、零行。这里的基线是 `b372b054`，不是已接受的性能基线 `a65`。

保留的 artifact 审计核对了 4,409 份基线收据与四次候选尝试的长度及 SHA-256。两臂前端均在 4 GiB 下完成 real64 和三项完整 JAR 用例，OOM 计数未增加。候选原生三项资源窗口的 `executionValid` 均为 `false`，后续候选阶段未执行。这证明 Attempt 071 后可用性问题仍未解决，不代表它毫无增量收益，也不是对 Attempt 072 的性能结论。证据：`/private/tmp/graphite-09836165-ci/audit.json`；原始 artifact SHA-256 为 `4f6c5b66f02de027fddd7587ec475dd9284e7902052f2a93548b7a5e162a5e44`。

### Attempt 072 正确性与纳入

语义证明复用候选在临时提交 `15f76cc8` 上通过 [Rust CI 46470860250](https://github.com/johnsonlee/graphite/actions/runs/46470860250)：真实 fixture 的 storage 256 项和 Cypher 436 项，其中全部 20 项 checked-node 用例均执行；Linux Clippy、互操作及 Kotlin/Rust 差异验证；Windows Check/no-clobber。主代理核对了源码文件，并将提取的测试行与完整日志逐一匹配。主 PR 纳入完全相同的产品文件和已测试的完整 storage 命令，不纳入临时 push 触发器。此前两次测试失败仍保留在 Attempt 072 历史中。证据：`/private/tmp/graphite-attempt072-push-15f7/receipt.json`，SHA-256 为 `cf3a0efe665916c1c2fe5aa34d30b958051275bd340cf665c35a7c5865a6b32b`。

这证明候选的正确性覆盖，不证明 real64 可用性或资源/延迟验收。下一轮 benchmark 必须执行新 head。协议的 C4 首次访问阶段和已预热 C1 阶段不能证明独立冷请求的可用性。此前的失败及所有未解决性能约束仍保持开放。

### b295 hosted Rust 验证

[Rust run 46476127987](https://github.com/johnsonlee/graphite/actions/runs/46476127987) 两个平台均通过。实际检出的 PR 合并提交 `214c6eb5` 与 `b295f401` 具有完全相同的源码树 `083b08c7e16fe21751595bee71a11f5f8135ccd7`。实际持久化 fixture 阶段通过全部 256 项 storage 和 436 项 Cypher 测试，无失败、忽略或过滤。全部 20 项 checked-node 用例已逐项与原始日志匹配。专用类型/portable-fact 互操作、Linux Clippy、Windows no-clobber 发布、1,042 项 HTTP 差异用例及 39 项 MCP 检查也通过。主代理核对了收据、六份证据摘要、源码树身份及记录的结果。证据：`/private/tmp/graphite-b295-ci/rust-receipt.json`，SHA-256 为 `c1c23d7c58ea595a16fca40ff1fca170845deebaf431e7242041115e1d86ca28`。

这验证了已发布 Attempt 072 的 Rust 依赖闭包，不验证独立的 Attempt 073 候选或 real64 可用性/性能。本次更新时，JVM CI 与配对 benchmark 仍未结束。另已准备在新进程中对相同 64 图发起单个请求的诊断，用于检查不依赖并发证明共享的冷准入；该诊断尚未执行，也不替代代表性性能协议。

### b295 hosted JVM 验证

[JVM run 46476127985](https://github.com/johnsonlee/graphite/actions/runs/46476127985) 在与 `b295f401` 相同的 PR 合并源码树上通过。原始日志显示 core、Cypher、Explore、IR、query、SootUp 和 webgraph 的测试及 Detekt 任务。覆盖率门禁报告七个模块的行覆盖率均为 100%（依次为 4,307 / 6,871 / 5,536 / 239 / 436 / 6,320 / 10,121 行）。Hive、Kotlin compiler 和 Tika 均在 `-Xmx4g`、correctness-only 模式下报告 `CORRECTNESS_PASS` 及完整 JAR 测试通过。不据此推断 JUnit 总用例数或单图性能结果。主代理核对了原始证据摘要、checkout 身份、模块任务行、覆盖率结果及语料结果行。证据：`/private/tmp/graphite-b295-ci/jvm-receipt.json`，SHA-256 为 `189e75fc86dbaa7c6836236a896d670accc62b7b3e86ce42c06f7ba3ef0aa0f4`。常规 hosted CI 现已完成；配对 real64 benchmark 仍在运行，累计可用性/资源/延迟验收仍未关闭。

### b295 real64 失败与 Attempt 073 纳入

[Benchmark run 46476128022](https://github.com/johnsonlee/graphite/actions/runs/46476128022) 在 `b295f401` 上失败。主代理独立读取了候选四份原始收据及响应体：caller-class 返回完整 HTTP 429 `cypher_integrity_budget_exceeded`，上限为 100,000,000 次检查；其余三个请求状态未知、响应不完整、响应体为零字节。四个对应的 `b372b054` 基线请求均返回 HTTP 200、零行。两臂前端均在 4 GiB 下完成 real64 及三项完整 JAR 正确性用例，OOM 计数未变。审计保留并核对了 4,409 份基线收据及四次候选尝试。候选三项资源窗口均无效，后续候选阶段未执行。这是又一次可用性失败，不是相对已接受基线的性能结果。审计：`/private/tmp/graphite-b295-ci/benchmark/audit.json`，SHA-256 为 `7cdfd08a2997151c740f1c72dfc13b2f948b9fdb184a742e4baed3da9d11fb9f`；原始归档 SHA-256 为 `8071f797cf3b9fadc1351f3aff1381417f1b189197949339081a8c0d0dcbf8a9`。

Attempt 073 暂时纳入，供下一轮 real64 检查。其完全相同的 storage 文件已通过 [Rust CI 46478681024](https://github.com/johnsonlee/graphite/actions/runs/46478681024)，产品提交 `c3ffa390`、仅验证提交 `dce8a4c6`：真实 fixture 的 storage 262 项、Cypher 436 项、全部 26 项 checked-node 用例、专用互操作、Clippy、Windows、HTTP 差异 1,042 项及 MCP 39 项检查。主代理核对了源码字节与原始日志；收据 `/private/tmp/graphite-attempt073-ci/receipt.json` 的 SHA-256 为 `51b390f2a96fc826b33a9c9b65cb4895cb5d925e0f0bfcc1e81b86006e8918c4`。不纳入临时触发器。新 head 的 hosted CI、real64 C4 可用性、独立冷 C1 准入及累计性能验收仍待完成。不从这些正确性检查推断收益或恢复。

### d598 本地 real64 C4 可用性诊断

使用已发布的精确 `d598ca1d` 源码树 `9f4bf6ea` 构建独立 release CLI（SHA-256 `a2c66852fedcbe66d190ac0c6e5b4d11ab374363e8205c551c1099f0f68e4625`）。在原始封存的 64 张图上并发执行四条原始请求，完整性检查预算保持 100,000,000 不变，**四条均返回完整的 HTTP 429 `cypher_integrity_budget_exceeded` 响应**。169 字节响应体的 SHA-256 均为 `1303abc0086b925c885d537c13e60ba2079e728cbcca74a2e5c4271ee95143ab`。这直接证明 Attempt 073 尚未恢复该负载的可用性。

随后执行的纯表达式恢复请求 `RETURN 1 AS ok` 通过。脚本遗漏了 `--metrics`，因此许可观测收到 HTTP 404：记录中的 `permitsReleased: false` 表示无法观测，并不证明许可泄漏。执行前后的源码、二进制身份和全部 3,555 个输入封存校验均通过。此前两次脚本准备失败（图 ID 顺序比较、HTTP 模块名称冲突）均已保留，均未发出查询。没有重跑四条产品请求来替换失败结果。

原始回执、响应体、身份信息及准备失败保存在 `/private/tmp/graphite-d598-availability-evidence/`。宿主存在后台 CPU 活动；这些仅为正确性与可用性证据，不构成性能验收。独立新进程冷请求及预算消耗归因仍待完成。

独立新进程冷 C1 诊断现已完成，使用同一精确二进制和 64 张封存图。唯一的原始四属性查询也返回上述完整的 169 字节 HTTP 429 预算响应。因此，不需要并发校验证明竞争也能复现失败。本次启用 `--metrics`，并在发出任何查询前验证该接口；失败后及纯表达式恢复请求成功后，活动查询数均回到零。执行前后全部 3,555 个封存校验及源码、二进制身份一致性均通过。证据：`/private/tmp/graphite-d598-cold-c1-evidence/`。这里的冷态指进程校验证明状态，而非操作系统缓存状态；仍仅作为可用性证据。下一步是预算消耗归因。

基于精确 `d598ca1d` 加私有补丁 `d68dd8ebab1a4de34514cec6bf10a131804c5d178ceaca620a0c055b2c93b188` 的第一层诊断，将四条 C4 失败定位到节点域准入校验。每条请求逐图计数差值之和都等于最终的 100,000,000，没有未归因计数或记录溢出。三条止于第 35 个选中数据源（`fixture-kotlin-compiler-02`），一条止于第 36 个（`fixture-kotlin-compiler-03`），尚未进入查询执行或关系校验。四条响应仍为完整的 429 错误；metrics、恢复请求及输入、源码封存检查均通过。Root 独立核对了原始 trace、响应哈希、补丁及四个源码文件哈希。证据：`/private/tmp/graphite-d598-budget-layer1-evidence/`。该插桩观测尚不能确定节点准入内部的主要消耗循环，也不能证明性能或替代未插桩版本的可用性失败。更细的阶段归因仍待完成。

已发布 d598 的[托管基准运行](https://github.com/johnsonlee/graphite/actions/runs/46484637470)也失败了。caller-class 请求返回完整的 429 预算响应；另外三份回执没有 HTTP 状态且为零字节。可信的 `b372b054` 控制器会在首个 worker 失败后停止服务进程组，关闭活动 socket；这解释了观测到的快速失败顺序，但不能确定三条缺失响应的状态。基线相同四条请求全部返回 200、零行。前端两端均在 4 GiB 下完成 real64 和三个整包 JAR 检查；候选后续查询阶段未执行。原始产物 SHA-256：`fd7beb3cca55261cda1318f0086c718f00bd71baa269d1d3e9b3b368dba0e838`；审计：`/private/tmp/graphite-d598-ci/benchmark/audit.json`。该失败运行不证明性能恢复。

第二层以互斥 callback 计数完成了同一组四请求诊断。每条请求都精确对应 100,000,000 次成功检查、一次拒绝检查，没有未归因工作。语义校验计费 56,557,087–56,832,331 次；规范索引检查 12,382,293–12,742,910 次；记录遍历 12,630,546–12,774,388 次；证明发布 11,890,759–12,017,447 次；引用记录边界检查 5,746,594–5,763,831 次。规范索引探测成功（没有回退），引用记录边界访问全部命中已有证明；本次消耗不能归因于回退核对或重复解析引用记录。四条请求仍返回完整的 429 错误，许可释放、恢复请求及输入、源码封存均通过。Root 从原始 trace 独立重算了逐图和逐请求总数。证据：`/private/tmp/graphite-d598-budget-layer2-evidence/`；原始 trace SHA-256 `2f3774b1d8c1f891d0fb09338b2376c09ceadf34c063a72ff17f16f4b5e91e28`。插桩会影响调度；这些计数描述本次诊断，不构成延迟或资源验收。

### Attempt 074 本地 C4 可用性

由 `b2e9b663` 加封存补丁 `900764af0027db29af1c3f935978d44a6a284585dcf2ab24ebf38df578082723` 构建的未插桩 release CLI，在相同封存的 64 张图和不变的 100,000,000-checkpoint 上限下，通过了原始四条并发查询。四条均为完整 HTTP 200，且与保留的带类型零结果 oracle 精确匹配。许可释放和纯表达式恢复请求通过。执行前后全部 3,555 个输入封存检查及源码、二进制身份检查通过。Root 独立核对了每份响应的长度、哈希，并将解析后的响应体与原始 oracle 直接比较。二进制 SHA-256：`6b3aa8c5b4e98000f8184b898ed02537f2912369b36097e2b3c52c4eb86e5483`；证据：`/private/tmp/graphite-attempt074-c4-evidence/`。这证明这四条请求的本地可用性得到改善；独立冷 C1、完整 hosted 门禁及累计代表性性能验收仍待完成。

独立新进程冷 C1 请求也使用同一精确未插桩二进制通过：完整 HTTP 200、原始 oracle 匹配、许可释放、纯表达式恢复请求成功，且执行前后身份及全部 3,555 个输入封存检查一致。Root 核对了原始响应及原始 oracle；响应体 SHA-256 为 `768eda6917c61c94622bb0bbedfc966ef424a1f0db23ffe4b97f7245eec125c0`。证据：`/private/tmp/graphite-attempt074-cold-c1-evidence/`。此前一次端口绑定准备失败没有发出查询，独立保留。该成功不依赖并发证明共享。保留 Attempt 074；完整 hosted 及累计性能验收仍未完成。

### 85a 完整 native 协议：关系准入仍失败

未改动的可信 b372 driver 完成已接受的 a65 基线端后，在精确 `85a453d8` 候选的首次访问阶段停止。基线完成 73 次 first-use、146 次 warmup、1,460 次 pressure、2,920 次 isolated 请求及容量检查。候选保留 53 份 first-use 回执：49 份完整成功响应，`schema-relationship-histogram` 的一份完整 HTTP 429 `cypher_integrity_budget_exceeded`，以及控制器停止服务后的三份零字节不完整响应。候选未执行 warmup、pressure 和容量检查。全部 3,557 个实际消费的输入/sidecar 封存前后检查通过；`executionValid: true` 不改变 `suitePassed: false`。Root 独立核对了全部保留的 first-use 响应长度及哈希。完整归档 SHA-256：`faa623a9d53a33c8c486f3690c6a55c6e1662efd88628185808ca0df72c52ca8`；证据：`/private/tmp/graphite-a65-85a453d8-correctness-evidence/`。宿主后台活动使计时观测仅供报告。

失败查询为 `MATCH (a)-[r]->(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c ORDER BY c DESC LIMIT 40`。源码检查确定了这些有效布局的准入下界：两次节点索引遍历，以及两个 CSR 方向每条访问弧各三次检查。registry 中有 19,438,099 个节点、21,081,153 条边，因此即使节点证明已热，查询执行前也至少需要 `2N + 6E = 165,363,116` 次 checkpoint。该算式仅针对已核实的清单，不假设任意历史别名或损坏 CSR 布局具有相同计数。保留 Attempt 074 原始 C4/冷 C1 的改善，但完整可用性仍未解决。

### Attempt 075：冷关系查询可用性

精确 `7c732dc2` 加补丁 `b93d86411401d5300993383ce80ceb136f165d39e2a0dc572e6aaa3cea9dc664` 的候选，在新进程中对全部 64 张图执行原关系直方图查询通过，没有查询预热或提高预算。完整 HTTP 200 响应体为 56,813 字节，SHA-256 `e9c714d402bdf6c03d004064e68296f1a3ffc7ec0f9fbe2e6389719a31c5f7ca`，与执行前固定的历史通过版本26b HEAD oracle 逐字节相同。许可释放、纯表达式恢复、源码/二进制身份及全部 3,555 个输入封存检查通过。Root 独立核对了原始响应体、回执及原始 oracle。二进制 SHA-256：`c23e1a1cee545f8564e9149d931c489fbc88599adbb4f08df40ed50c8bfbde68`；证据：`/private/tmp/graphite-attempt075-cold-evidence/`。这验证了冷节点准入、关系准入及该查询能共同满足不变上限。完整负载、修正后的 fixture CI 及性能/资源验收仍待完成。

### 85a 线上门禁确认关系准入失败

[85a 线上基准](https://github.com/johnsonlee/graphite/actions/runs/46496299566)失败，候选保留 52 份首次访问收据：48 个完整 HTTP 200 且结果与基线一致；关系统计查询在 100,000,000 次完整性检查处完整返回 HTTP 429；快速失败关闭服务后，另有三个零字节、无 HTTP 状态的响应。候选未执行预热和压力阶段。两端前端的正确性、覆盖范围及 4 GiB 堆检查均通过，主机 OOM 检查通过。常规线上 CI 通过；可选 type fixture 的覆盖限制及待执行的工作流修正仍按前文保留。Root 独立核对了归档哈希、全部 52 份候选原始响应的完整性及状态，以及七项前端检查。证据归档 SHA-256：`3d1e5e9586465605c28c1a0d6e1297b8e4e273815078463fbf277516399225ea`；审计：`/private/tmp/graphite-85a-ci/benchmark/audit.json`。此结果确认了此前本地失败，不能用于评价 Attempt 075。

### Attempt 075 完整原生协议

干净提交 `bc08801e` 完成了原有 accepted-a65/native 双端协议，八项 suite 检查全部通过。每端均在 64 图范围完整消费 73 次首次访问、146 次预热及 1,460 次 C4 压力请求；原选择规则产生基线 2,920 次、候选 2,560 次独立请求。两端全部 73 个完整带类型首次结果完全一致。原有作用域断言、独立冷启动 64 图并发错误／恢复探测及 OOM 检查通过，3,557 项输入与元数据前后完整性检查通过。恢复探测不能证明饱和或确定性的截止时间到期行为。Root 独立核对了证据哈希、全部 146 个原始首次响应的哈希／状态及 suite 检查；完整原始响应审计覆盖全部保留收据。归档 SHA-256：`8e38a60f3a2c1fb0b198d09b719475b1cbbd45567ee8abd454c91fd546688423`；证据：`/private/tmp/graphite-a65-bc08801e-correctness-evidence/`。

**正确性与可用性的进展不能证明性能恢复。** 仅供报告的观察仍显示明显增长：首次访问 CPU 1.74→35.67 秒，RSS 5,132,873,728→10,685,112,320 字节；压力阶段 CPU 8.16→113.63 秒，RSS 5,200,543,744→10,690,736,128 字节。两跳查询 C4 p50 为 0.404→1,155.690 毫秒（增加 1,155.286 毫秒），p95 为 2.691→1,210.247 毫秒（增加 1,207.556 毫秒）；关系统计查询 p50 为 53.174→688.768 毫秒，p95 为 105.714→740.764 毫秒。各用例以全部 20 次压力响应计算 nearest-rank 分位数。主机后台活动使本轮不能作为正式验收，但不证明回归由环境造成，也不豁免这些回归。保留已验证的可用性修复；宣告累计恢复前仍须调查重复查询校验与内存开销。修正后的 fixture CI 及全部累计资源／延迟要求仍未完成。

### bc08801e 冷启动 64 图 RSS 归因

一次额外诊断使用未改变的干净 `bc08801e` 二进制、原冷启动 64 图关系统计请求及固定历史预期，仅增加查询前后的 `/proc/<pid>/smaps`、`smaps_rollup` 和 `stat` 快照。完整响应、许可释放、恢复及全部 3,555 项输入完整性检查通过。Root 独立核对每项证据哈希，并从原始快照重算映射 RSS。总 RSS 从 3,822,264,320 增至 10,324,729,856 字节；名为 `graph.nodeoffsets` 的映射贡献 4,194,304→5,436,821,504 字节（增加 5,432,627,200），`graph.nodedata` 贡献 4,194,304→805,658,624 字节（增加 801,464,320），无名称映射增加 267,128,832 字节。此诊断直接识别了主要文件驻留增量，但未据此为各个映射指定调用者／锚点角色，也未确定全部分配原因。快照采集耗时 92.54/164.61 毫秒，且不是原子快照；这些时长不是性能证据。证据：`/private/tmp/graphite-bc088-rss-evidence/`，包含原始快照及 `evidence-seals.json`。保留的 64 图输入清单包含 5,436,672,816 字节的偏移文件。完整偏移校验仍须检查每个槽位，包括别名和稀疏空洞；减少驻留不能跳过这些检查。

### Attempt076 完整协议及保留的查询改善

冻结补丁 `902a44ba0951efed2af021b1928480c3cdd6e3f2e16ddabb36cd2d151900f866` 通过14项node-integrity、完整响应HTTP重载测试、Cypher441/Explore174及两包Clippy；源码和30项fixture封存通过。本地可选类型fixture覆盖限制仍记录于 `/private/tmp/graphite-attempt076-validation-evidence/`。原accepted-a65双端完整协议八项检查均通过：每端73次首次访问、146次预热、1460次C4压力、2920次独立请求，73个完整带类型首次结果完全一致，原作用域断言、独立冷启动64图恢复/OOM探测及3557项前后封存通过。Root独立核对全部146个原始首次响应的哈希/状态及证据封存。源码明确为e8d2加已审查补丁，并非干净e8d2；二进制SHA `979b9109c423e1e282eebb020bee79d7fdccbd68c94fcdfe11095a6e5ee0f67d`。归档SHA `1f8faed66d72bfb92d9a8ddbfece9d4296346e08d8e639e5d9c8452f6ea747a2`；证据 `/private/tmp/graphite-a65-attempt076-correctness-evidence/`。

保留已验证的改善，不宣称累计验收完成。相比前一轮075，两跳C4 p50/p95从1155.690/1210.247降至0.854/2.911毫秒，关系统计从688.768/740.764降至49.682/94.896毫秒，压力CPU从113.63降至7.11秒（本轮a65为8.41秒）。这是存在后台活动的顺序运行报告观察，不能视为受控因果估计。当前首次访问CPU仍为33.80秒，对应a65为1.78秒；压力峰值RSS仍为10,688,720,896字节，对应5,183,995,904字节。冷CPU、内存、所有剩余逐用例延迟约束及构建验收仍未完成。恢复探测不能证明饱和或确定性超时行为。

### e8d2 线上 fixture 覆盖修正已执行

[e8d2 Rust 运行](https://github.com/johnsonlee/graphite/actions/runs/46503622776)通过，完整库步骤实际设置了原索引fixture、全部五种类型wire fixture、继承／类常量fixture及四项严格标志。此前提前返回的七项storage测试均实际执行，同时执行两项075回归、全部27项checked-node及六项SID测试；storage269/Cypher437、HTTP对照1042及MCP39通过。Root独立核对原始日志哈希、fixture环境及精确测试名称。合并树 `bc32e3257d8ec51cca08c24936eb834b2349cc4b` 与e8d2一致。Linux日志SHA-256：`b6d35a6d88e65cd982a8b3846b51886d21bb438fd6f78b9fe37abf2b4afc3f29`；审计 `/private/tmp/graphite-e8d2-ci/rust-audit.json`。这证明工作流修正在075上已实际执行，不能提高本地可选fixture报告数量的证据强度，也不能认证后续076/077版本。e8d2所有常规工作流通过；其基准单独跟踪。

### Attempt077 完整协议及保留的驻留内存改善

累计076+077补丁 `22729d86c470e78cf169316d05869de218865753315f3783efdcecf0e4bf90a1` 通过全部32项checked-node、映射资源失败注入测试、storage报告275项/Cypher441项及两包Clippy。原始日志和哈希已独立核对；本地七项可选fixture提前返回仍明确披露，e8d2线上实际执行证据独立保留。验证：`/private/tmp/graphite-attempt077-validation-evidence/`。原accepted-a65/native双端完整协议随后八项检查均通过。每端完整消费73次首次访问、146次预热、1460次C4压力及2920次独立请求，73个带类型首次结果完全一致，原作用域、独立冷启动64图恢复/OOM及3557项前后封存通过。Root独立核对全部146个原始首次响应的正文/状态与证据哈希。源码身份为8d2加已审补丁，二进制 `18fcdcc10e102b1f58180ddf05cfa8da5f7123d3e73d41b3a5efc587a03d3ad6`；归档SHA `45d230554b9519e66c325bd98a1139a003efdbcd4042d671e9cd5ed65a49928b`；证据 `/private/tmp/graphite-a65-attempt077-correctness-evidence/`。

保留目录映射路径的改善。首次访问峰值RSS从076的10,682,179,584降至5,486,104,576字节；本轮a65为5,134,708,736字节，仍增加6.84%，超过5%上限。压力RSS为5,414,490,112，对应a65为5,188,091,904字节。首次访问CPU仍为32.59秒，对应1.50秒；压力为7.28，对应8.39秒；加载为23.71，对应22.75秒。C4 wrapped-DISTINCT p95为43.993，对应6.791毫秒；前一轮076为44.726，对应41.179毫秒，因此保留全部样本，不能从这些顺序运行的报告观察推断环境成因或正式恢复。冷CPU、首次访问RSS、剩余逐用例延迟约束及构建验收仍未完成。此结果不证明共享容器或旧世代锚点回退路径有同等RSS收益。既有恢复探测不能证明饱和或确定性截止时间到期行为。

### e8d2 线上基准完整通过

[e8d2线上基准](https://github.com/johnsonlee/graphite/actions/runs/46503622639)对照可信目标 `b372b054`，通过七项前端及八项原生检查。两端均在64图范围完成73次首次访问、146次预热、1460次C4压力响应，并按未改变的选择规则完成2760/2560次独立响应及每端10份容量收据。全部73个查询文本及完整带类型首次结果完全一致。完整审计核对8,698份响应收据的长度／哈希、4GiB堆正常退出、OOM计数未变及既有并发错误／恢复探测。Root独立核对归档哈希、全部146个首次响应的正文哈希／状态、73个跨端带类型结果及两套检查。证据归档SHA `d7e6cb2fa12c49e7c16a97f93d907390f80a95d53519b78e33ed8c485c4df0f6`；审计 `/private/tmp/graphite-e8d2-ci/benchmark/audit.json`。e8d2全部工作流现均成功结束。这证明075的线上正确性／可用性门禁通过，不证明正式性能验收或后续候选的线上覆盖完成。

### 前置 PR review：构建边界与资源观测

前置 #239 的 `d33f6c7f` 将 fork 进程 CPU 与专用 cgroup 的总 CPU 分开记录，增加起止时刻的 RSS 构成而不将其当作峰值构成，通过版本目录解析 Gson，并将测试框架额外的事实断言移到采样结束后；生产校验与映射读回仍在计时窗口内。后置核验失败仍使该臂无效。原始分片的独立哈希在输入删除后仍被保留。

冻结补丁 `3ac2126cfe18534253393f8bd9439eeaf9cc3c4c038fda9398b2794f68b68b11` 通过 78 项 Rust 测试、显式子进程测试和 all-target Clippy。旧产品 `b372b054` 与具有事实写入能力的 `27f88939` 均在显式声明事实 API 预期的情况下通过两项生产写入测试、七项资源测试，并成功构建 JMH JAR。真实 fork smoke 覆盖专用、不可用、共享 cgroup，以及生成的 JMH fork 中止；六份堆保护收据均记录 4 GiB，未发生 OOM。主代理独立核对源码身份、XML 和原始收据。证据：`/private/tmp/graphite-pr239-validation/evidence/`。

首次 feature 验证准备错误地覆盖了旧版 Gradle 构建文件，缺少产品依赖而编译失败；该失败记录保留。恢复 feature 原始构建文件后修复了准备问题，仅重跑受影响的 feature 验证。这些是测试框架正确性检查，不是性能验收。此前性能观测不变；此新提交的 hosted 验证仍待执行。

### d33 前置 CI 的恢复测试失败

[d33 Rust 运行](https://github.com/johnsonlee/graphite/actions/runs/46515572094) 中 `only_one_recoverer_repairs_a_killed_publishers_exact_files` 失败：存在旧 sidecar、尚未发布的窗口中，最终两个恢复调用均返回 false（另外 137 项 CLI 测试通过）。该恢复代码与 `b372b054` 相同，但已有问题不豁免失败门禁。基于精确 `d33f6c7f` 的私有测试诊断补丁记录拒绝阶段并保留失败现场，不增加重试或改变判断。Linux 定向测试通过，随后普通并行套件的 138 项 CLI 测试全部通过。原 CI 失败未复现，仍未解决。独立的同步 fork 探针证明继承的描述符可能延长文件锁持有时间，但不能据此确定本次 CI 失败的原因。原始源码、日志与封存：`/private/tmp/graphite-d33-recovery-review/evidence/`。

### 前置版本和产品版本的 hosted 验证

前置基准使用可信的 `eb362600` 控制器，对比 `eb362600` 和 `d33f6c7f`。产品基准对比 `d33f6c7f` 和 `0f4937bf`，两臂均使用可信的 `d33f6c7f` 控制器。两次运行分别通过七项前端和八项原生检查。每臂均有七份 JVM 堆回执，堆上限均不超过 4 GiB，进程正常退出。产品候选记录了 67 项生产者事实后置核查，覆盖 64 个分片及三个整包 JAR。`0f4937bf` 的 Rust 工作流还通过了 1,042 项 HTTP 差分检查和 39 项 MCP 断言。发布恢复测试在前置版本失败，在产品版本通过一次。这些运行早于后续本地修复。[前置基准](https://github.com/johnsonlee/graphite/actions/runs/46515571984) · [产品基准](https://github.com/johnsonlee/graphite/actions/runs/46515571315) · [产品 Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46515572071)

**每次基准**的 73 个查询都选中 64 张不同的图，两臂完整的类型化响应逐项一致。每臂分别保留 73 份首用、146 份预热、1,460 份压力、2,760 份隔离和 10 份容量请求的回执。每次基准的 8,898 份响应正文均已独立核对字节长度与 SHA-256。三项 OOM 计数始终为零。前置运行器另行报告的套接字限流计数从 0 升至 183。两份 hosted 报告均标记为 `performanceAcceptance=false`。

只有产品基准在配对运行中实际使用了修正后的采集器。两臂构建回执均已完成。运行器拒绝为任一臂创建专用 cgroup，因而无法取得包含 fork 及其后代进程的总 CPU。下表保留各项观测的实际范围。原始回执中的匿名、文件映射和共享 RSS 是阶段起止时刻的采样值，峰值 RSS 单独测量。

| 阶段及 CPU 范围 | 基线 CPU（秒） | 候选 CPU（秒） | 基线进程峰值 RSS（字节） | 候选进程峰值 RSS（字节） |
| --- | ---: | ---: | ---: | ---: |
| 构建/保存，仅 JVM fork | 512.82 | 604.15 | 4,573,691,904 | 5,576,638,464 |
| 加载，服务进程 | 39.58 | 39.65 | 4,007,837,696 | 3,977,060,352 |
| 首用，服务进程 | 3.28 | 56.37 | 5,156,741,120 | 5,487,816,704 |
| 压力，服务进程 | 21.08 | 16.67 | 5,196,181,504 | 5,416,435,712 |

本次 hosted 配对的首用 CPU 增加了 53.09 秒。fork 自身的构建 CPU 不包含后代进程，无法据此判断总 CPU 是否满足限额。前置版本原始证据归档 SHA-256 为 `c2e7253eba7fe3af557e88b777b439aedb8e8f0b73e57b38fd0ecf20a39160d3`，产品版本为 `214be9e68be18b0bf0f1cb79eb9801b50b37c675fe15bddb51fa986b9f19f399`。

### d176 的 hosted 失败与 5a70 恢复验证

`d176a71e` 的首轮 hosted JVM 检查失败。Linux 保留的 XML 记录 3,218 项已执行测试，无失败或跳过，随后因 webgraph 的 27 项 Detekt 违规停止；这不代表 webgraph 全部测试或覆盖率通过。Windows 实际执行三项选定测试，均未跳过：句柄生命周期单元测试通过，两个生产保存用例均在首次发布到不存在的目标时遇到 Win32 错误 5，尚未执行同目录保存断言。两个暂存索引写入器的可写映射会在通道关闭后继续存在，这是需要验证的具体机制，不能仅凭错误码确定为唯一原因。本地 `f53c5fd7` 针对 lint 违规重构清理逻辑，`9bf90e9f` 在 Windows 使用可确定关闭的定位索引写入，验证仍待完成。原始 XML 和日志保存在 `/private/tmp/graphite-d176a71e-ci/`。

[5a70 Rust 工作流](https://github.com/johnsonlee/graphite/actions/runs/46526488871) 已通过。主代理独立核对了 Linux 原始日志摘要，以及两个克隆描述符用例、原 killed-publisher 恢复用例和全部 140 项 CLI 测试的实际成功执行。原 d33 失败仍保留为历史证据；当前候选通过不能证明继承描述符是该历史失败的唯一原因。Linux 日志 SHA-256：`8621cfc9728244f3073f951dbd676c2f6e9d363dd569377db20848df3454e91a`。

[d176 Rust 工作流](https://github.com/johnsonlee/graphite/actions/runs/46527018563) 也已通过。独立核对 Linux 原始日志，确认两个克隆描述符用例、原 killed-publisher 恢复用例、145 项 CLI 测试，以及带夹具的完整库测试步骤中的 441 项 Cypher 测试通过。五项目录捕获测试均实际执行：无关非法名称不阻断查询，但拒绝部分复制／指纹；组件读取错误传给相应消费者；捕获重查目录成员和文件身份；非普通文件的事实标记报错；非法事实命名空间不能变为空清单。源码审查确认这五项测试断言具体值和错误，没有因缺少可选夹具而提前返回。这补齐了它们的 hosted 单元测试证据，不代表另行安排的真实服务 HTTP 检查、Windows 发布失败或性能验收已解决。原始日志 SHA-256：`74696402df0f76ce8acab9af4696bbb28868a5bdc36423fe6f27a0b9c851223f`。

### 196f 最终提交的 hosted 检查

[196f JVM 工作流](https://github.com/johnsonlee/graphite/actions/runs/46535731194) 完成 Linux 构建，但覆盖率门槛失败：core 4,305/4,350 行，webgraph 10,454/10,504 行；其余五个模块达到 100%。独立 Windows 作业的八项必需用例通过，未跳过。覆盖率审计区分了 core 的 44 行兼容桥接及默认 preservation 正文，以及 webgraph 的 31 行 Windows 专属代码、1 行 Darwin 专属代码和 18 行失败／回退路径。通过的 Windows XML 不是覆盖率数据；没有降低阈值或授予平台例外。Linux ARM/macOS 原生锁的实际执行仍未验证。

[196f benchmark](https://github.com/johnsonlee/graphite/actions/runs/46535731309) 的七项前端、八项原生正确性／OOM 检查通过。产品配对为 `5a70adb7` → `196f110b`，可信 harness 为 `5a70adb7`，并非已接受的 a65 性能基线。审计确认 64 图源输入一致，全部 73 份首用完整类型化响应一致，并核对响应长度及 SHA。两侧各完成 146 次预热和 1,460 次压力请求；按既定 isolated 选择器，基线完成 2,720 次、候选完成 2,760 次请求。两侧各保留四项图范围断言、十份容量回执、四项 JMH 正确性用例及七份 4 GiB 堆回执；原生 OOM 计数未变化。后续响应回执仅核对状态／数量，未独立重新散列全部响应。

Hosted 资源观察仍仅作报告：首用服务进程 CPU 为 3.21 → 63.41 秒（增加 60.20 秒），进程峰值 RSS 为 5,161,570,304 → 5,486,804,992 字节（增加 325,234,688 字节，约 6.30%）。这些结果不代表性能恢复。该已发布提交仍实施全域准入，不包含隔离的按依赖校验替代方案。原始证据 artifact 15435674865 的 ZIP SHA-256 为 `4068bf3036874f8c5684db05049bfa0f29ad658f935508d4964bbd955d7b47ed`。
