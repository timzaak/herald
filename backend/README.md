# Backend

Rust workspace（22 crate，`backend/Cargo.toml` 为根），Herald 多租户认证与授权后端。

## 分层地图

- **domain** — `domain`（业务实体与端口 trait，零外部依赖）、`entity`（数据库实体）。
- **infra** — `infra`（仓储等外部适配器实现）、`infra-stripe` / `infra-creem` / `infra-iap` / `infra-wechatpay`（各支付渠道适配）。
- **core** — `herald-core`：六边形架构装配点（re-export domain/entity/infra）+ 配置与第三方集成。
- **api** — `api-base`（HTTP 基础设施：中间件、错误、限流）；领域子 crate：`api-auth`（登录/注册/reauth/改邮箱等）、`api-oauth`（第三方登录与外部 MCP 资源授权服务器侧）、`api-admin`（管理台）、`api-billing`（计费与入站支付 Provider webhook）、`api-points`（积分）、`api-mcp`（MCP 端点 `/mcp/{realmId}` 及外部资源 OAuth 凭证验证）、`api-ext`（API Key 外部 API）；`api` 聚合各子 crate 成统一路由/服务器。
- **运行时** — `app`（可执行入口）、`worker`（后台任务）。
- **测试支撑** — `test-db`（测试数据库连接）、`test-support`（schema 隔离测试上下文与公共 helper）、`integration-tests`（SDK 集成测试，见下）。
- `config/` 为运行配置 TOML，非 crate。

## Webhook：入站与出站是两套能力（文件同名，语义相反）

- **入站**（支付 Provider → Herald，回调验签与履约）：`api-billing/src/webhooks.rs` 及同目录 `webhook_*` 文件；补偿任务 `worker/src/jobs/webhook_compensation_job.rs`。场景测试在 `api/src/tests/scenarios/billing/`。
- **出站**（Herald → 接入方，Outbound Webhook 事件推送）：
  - `domain/src/webhook_outbound.rs` — 事件模型与目录、订阅状态机、签名
  - `infra/src/webhook_outbound.rs` — 订阅管理与事件扇出持久化的 Postgres 仓储
  - `api-admin/src/webhooks.rs` — 管理台订阅管理端点（`webhooks.view` / `webhooks.manage`）
  - `worker/src/jobs/outbound_delivery_job.rs` — 后台投递、重试与自动暂停
  - 事件发出点分散在各业务 crate（搜索 `OutboundEventType::`）；场景测试 `api/src/tests/scenarios/webhook_delivery_scenarios.rs`、`webhook_subscription_scenarios.rs`
  - 契约文档：`docs/prd/integration/webhook-event-push.md`

## 外部 MCP 资源授权：跨 crate 能力（mcp-server-auth）

授权服务器侧、白名单管理与资源侧验证分布在多个 crate（PRD `docs/prd/integration/mcp-server-auth.md`）：

- **授权服务器侧（api-oauth）**：`src/cimd.rs`（CIMD 自证客户端解析）、`src/external_token.rs`（外部 resource 令牌签发/轮换）、`src/mcp_metadata.rs`（授权服务器/资源元数据）；authorize/token/consent 既有热路径内联了 resource 白名单与 CIMD 分支
- **白名单管理（api-admin）**：`src/mcp_resources.rs` — 管理台外部 resource 白名单 CRUD（`settings.view` / `settings.manage`）
- **仓储（infra）**：`src/mcp_resources.rs` — 白名单与同意记忆仓储，authorize/token 热路径与管理台 CRUD 共享同一查询（白名单语义不漂移）
- **领域与实体**：`domain/src/client/cimd.rs`（CIMD 安全矩阵：SSRF 出口地址矩阵、元数据文档校验）、`entity/src/external_mcp_resource.rs` / `external_resource_grant.rs`、migration 0011
- **资源侧（api-mcp）**：`src/mcp_oauth_auth.rs` — 外部 MCP server 上经 Herald 签发 OAuth 凭证的验证中间件
- **前端**：settings 白名单 Tab 与 consent 页 CIMD 标识（`frontend/`，见 frontend/README.md）
- 场景测试：`api/src/tests/scenarios/mcp_external_resource_scenarios.rs`；demo 见 `demo/e2e/{realm-admin,regular-user}/external-mcp-*`

## 两类场景测试的选择

1. **schema 场景测试** — `api/src/tests/scenarios/`：用 axum `oneshot` 直接打 HTTP 路由（Bearer/表单体），在 `SchemaTestContext` 的 schema 隔离库上断言状态码、权限、隔离等 API 契约。按用户故事命名并在头注释引用故事 ID（如 US-RU-016）。验证后端路由行为/权限/领域规则时写在这里。
2. **SDK 集成测试** — `integration-tests/tests/sdk_*`：经 `herald_sdk::Client`（API Key 认证）打真实 API，验证 SDK 方法与 wire 契约。验证 SDK 暴露面（方法、参数、错误映射）时写在这里。

## 其他入口

- 测试与脚本命令表：仓库根 `scripts/index.md`
