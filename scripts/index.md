# 如何运行测试

优先运行本次改动涉及的测试；将 `<...>` 替换为实际文件或测试名。

| 测试 | 运行目录 | 命令 |
| --- | --- | --- |
| 后端 | 项目根目录 | `uv run scripts/backend-test.py -- <test_name>` |
| 前端 | `frontend/` | `npm run test:run -- <测试文件>` |
| Node SDK | `sdk/node/` | `npm run test:run -- <测试文件>` |
| Web SDK | `sdk/web/` | `npm run test:run -- <测试文件>` |
| Rust SDK | `sdk/rust/` | `cargo test <test_name>` |
| Demo | 项目根目录 | `uv run scripts/demo-test-runner.py "demo/e2e/<file>.e2e.ts" --run-id <唯一ID> --no-ngrok` |

- **准备**：后端需 uv、Rust、cargo-nextest 和 Docker；JS 项目先在对应目录执行 `npm ci`，Demo 另在 `demo/` 执行 `npx playwright install chromium`。后端和 Demo 脚本自动管理所需环境。
- **健康检查（Doctor）**：Demo 驱动前或失败后执行 `uv run scripts/demo-health.py`（检查容器、前后端端点、默认管理员登录与代码指纹是否漂移）；后端测试容器由 `test-start.py` 在启动时校验 PgDog SQL、Redis ping 与 OpenLDAP StartTLS。
- **日志与证据**：后端看 `backend-test-output.log`；Demo 看 `demo/test-results/runs/<run-id>/playwright-output.log`、`demo/test-results/unified-logs/` 与 `log/{backend,frontend}-demo.log.*`；其余看终端。
- **重试**：保留失败日志，修复后重跑原命令；后端场景测试默认每次 setup 随机选 Redis/Memory 缓存后端，复现需按 `backend-test-output.log` 中 `SchemaTestContext test=` 行用 `TEST_CACHE_BACKEND=redis|memory` 固定复跑（见 `backend/README.md` 缓存后端测试）；Demo 每次换新 run ID，单用例筛选可追加 `--grep "<测试标题>"`，通过后重跑整文件。
- **结果**：零用例、类型检查和编译成功不等于测试通过；未运行须说明。测试入口变更时同步更新本文件。
- **前端路由树约定**（真实树/镜像树/公共页三组入口）见 `frontend/README.md`。

## 其他运行入口

| 用途 | 命令 | cwd | 前置条件 | 健康检查(Doctor) | 结果/证据位置 | 清理边界 |
| --- | --- | --- | --- | --- | --- | --- |
| 后端格式检查 | `cd backend && cargo fmt --all -- --check` | 项目根 | Rust、rustfmt | 命令退出码 | 终端 | 无产物 |
| 前端静态检查 | `npm run lint` | `frontend/` | Node、npm | 命令退出码 | 终端 | 无产物 |
| 前端格式检查 | `npm run format:check` | `frontend/` | Node、npm | 命令退出码 | 终端 | 无产物 |
| Markdown 死链检查 | `uv run scripts/check-markdown-links.py [--report <path>]` | 项目根 | uv | 命令退出码 | 终端（`--report` 时另写文件） | 自行删除报告 |
| 任务 DAG 环检测 | `uv run scripts/check-task-dag.py` | 项目根 | uv | 命令退出码 | 终端 | 无产物 |
| scripts 自身单测 | `uv run python -m unittest discover -s scripts/tests` | 项目根 | uv | 命令退出码 | 终端 | 无产物 |
| Demo 环境启动 | `uv run scripts/demo-start.py` | 项目根 | uv、Docker | 启动末自动校验；独立跑 `uv run scripts/demo-health.py` | `log/{backend,frontend}-demo.log.*`、`log/runtime/demo-build-fingerprint.json` | `uv run scripts/demo-stop.py`（默认保留 `log/` 证据；加 `--clean-logs` 删日志） |
| Demo 健康检查（Doctor） | `uv run scripts/demo-health.py [--backend-only] [--skip-auth] [--json]` | 项目根 | uv、Docker | 即健康检查入口 | 终端 / JSON | 只读无产物 |
| Demo 环境停止 | `uv run scripts/demo-stop.py [--clean-logs]` | 项目根 | uv | — | 终端 | 仅停进程/容器并删运行时指纹；默认保留服务日志 |
| Demo 批量编排 | `uv run scripts/demo-run-all.py <子命令>`（discover/checkpoint/record/block/scan/cluster/finalize） | 项目根 | uv、Demo 环境 | `uv run scripts/demo-health.py` | `demo/test-results/` | `uv run scripts/cleanup-demo.py [--what-if]`（默认仅清临时 unified-logs；删 `.ai/` 证据需 `--include-evidence`） |
| Demo 失败摘要 | `uv run scripts/demo-failure-summary.py <results.json> [--ci]` | 项目根 | uv、Playwright JSON 报告 | 命令退出码 | CI 写 `$GITHUB_STEP_SUMMARY`，本地打印终端 | 无产物 |
| Demo 单次日志清理 | `uv run scripts/cleanup-test-logs.py --run-id <id> --test-name <name> [--what-if]` | 项目根 | uv | — | 终端 | 仅清理指定 run-id 日志（验收留证前勿清） |
| 后端测试容器启/停 | `uv run scripts/test-start.py` / `uv run scripts/test-stop.py` | 项目根 | uv、Docker | `test-start.py` 内置 PgDog SQL / Redis / LDAP 探针 | 容器 `cas-test-*` | `test-stop.py` 移除容器，保留 `backend-test-output.log` |
| ngrok 隧道（第三方回调调试） | `uv run scripts/ngrok-tunnel.py` | 项目根 | uv、Docker | 终端公网 URL 输出 | 终端 | 手动停止 |
| 后端全量验收 | `uv run scripts/backend-test.py` | 项目根 | uv、Rust、cargo-nextest、Docker | DDL guard 与容器探针 | `backend-test-output.log` | 结束后自动停容器；日志随下次运行覆盖 |
| t-push 门禁+提交推送 | `uv run scripts/push.py -m "<message>" --ci-session <id> [--force-checks] [--verbose]` | 项目根 | uv、git、按改动区域所需工具链 | 各区域单测/构建/格式检查 | 终端（每步一行状态，失败附失败步骤日志尾部与路径）；每步 CI 日志在系统临时目录 `t-tools-push-ci/<repo>-<session>.logs/`，区域 CI 缓存同目录；`--verbose` 输出全量 | 无仓库产物（临时缓存/日志随系统清理） |
| 发布版本 | `uv run scripts/release.py [X.Y.Z] [--dry-run] [--yes] [--no-push]` | 项目根 | uv、git | 命令退出码 | release commit 与 `vX.Y.Z` tag | — |
| Docker 镜像构建 | `uv run scripts/docker-build.py` | 项目根 | uv、Docker | 镜像构建退出码 | 本地镜像 | 自行删除镜像 |
| Markdown 相对路径转为根路径 | `uv run scripts/fix-relative-paths.py` | 项目根 | uv | 命令退出码 | 就地修改 Markdown | 无 |

## 缺口

- 无 `scripts/ci.py`；t-push 本地门禁由 `scripts/push.py` 承担（内置 `--ci-session`，按 backend/frontend/demo/sdk-web/sdk-node 区域运行局部 CI）。
- `scripts/deploy/` 被 gitignore（含服务器 IP 与密钥），不在此索引。
