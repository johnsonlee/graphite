# CI 脚本

[English](README.md) · 简体中文

CI 辅助脚本主要使用 TypeScript 编写，由 Bun 直接执行。覆盖率门禁
`check-coverage.py` 使用 Python 标准库 XML 解析器校验全部七个 JVM 模块的
Kover 报告，严格执行 100% 行覆盖率阈值；报告缺失、畸形、模块重复或未知、
覆盖行数分母为零都会失败。控制台日志和未配置规则的原生 Kover 校验任务
不能替代这些证据。Bun 运行时版本固定在
`package.json` 的 `packageManager` 字段中；`bun.lock` 固定开发依赖版本。
脚本使用内置模块及现有的 `gh`、Java 和二进制检查工具，没有运行时 npm 依赖。

| 目录 | 职责 |
| --- | --- |
| `benchmark/` | 导出、提交和校验[本地 real64 证据](../../benchmark/README.zh.md#提交本地压测证据)。校验 workflow 和产品版本身份后更新托管报告评论。 |
| `checks/` | 检查实际 CLI/JVM 启动行为，以及 Linux 发布二进制的静态链接情况。 |
| `release/` | 解析发布标签，支持恢复草稿上传，并发布内容不可变的 release。 |

仓库根目录 [`benchmark/`](../../benchmark/README.zh.md) 中的 Rust 控制器负责执行
benchmark、校验 correctness/OOM 证据并生成报告。TypeScript benchmark 辅助脚本
负责通过 GitHub 接口发布评论。

在本目录运行与 CI 相同的校验：

```sh
bun install --frozen-lockfile
bun run check
bun test
python3 -m unittest discover -s . -p test_check_coverage.py -v
python3 -m unittest discover -s benchmark -p 'test_local_*.py' -v
```

类型检查与运行时执行分开进行。测试使用临时 fixture 和模拟的 GitHub 接口；
release 集成测试还会运行真实 `gh` CLI，通过 Unix socket 访问本地 HTTP API，
使用隔离配置和假 token。它覆盖上传、草稿恢复、分页、摘要缺失时的下载校验，
以及已发布版本的只读重跑，不实际发布 release 或评论。此测试验证客户端传输，
不能验证 GitHub 权限或发布策略。运行需要 `gh` 和 Unix 系统；真实预发布仍是单独的发布操作。Rust workflow 还会用真实 Rust CLI、JVM frontend
和 Linux 二进制运行 `checks/` 中的检查。JVM 配置断言位于 `benchmark/jvm/`，
通过实际 frontend 进程内的 MXBean 读取生效配置；TypeScript 负责准备检查，
并比较保存的图产物。这些集成测试需要 JDK 17。

必需的单元测试 job 检查 PR 中的脚本。benchmark workflow 检查可信控制器快照
中的评论发布程序。评论 workflow 使用可信默认分支 workflow 版本中的发布程序，
将下载的报告视为数据读取。`.github/` 下的所有内容均受 owner 审查规则保护。
