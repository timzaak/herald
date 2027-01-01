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

## 企业统一身份中心

- `api-admin/src/identity_center.rs` 管理员工组、应用分配、返岗确认、Realm 签名证书、SP 信任和出站 SCIM 配置。
- `api-auth/src/user_portal.rs` 提供员工门户，`saml_idp.rs` 处理 SP 发起的 SSO，`eic_access_gate.rs` 供各登录与发码入口核验准入。
- `domain/src/identity_center.rs` 定义准入判定，`infra/src/identity_center.rs` 读取当前分配并在事务中生成供给任务。
- `worker/src/jobs/scim_outbound_job.rs` 处理下游开通和停用。`outbound_scim.allow_loopback_in_non_prod` 仅供非生产环境连接本机服务。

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

## 短信区域路由：跨 crate 能力（support-phone）

区域路由、多语言短信与发送预算分布在三处（PRD `docs/prd/auth/support-phone.md`）：

- **路由决策与通道（core）**：`core/src/third/sms.rs` — 路由配置模型、地区→通道白名单匹配、模板语言优先选择与 Aliyun/Twilio Provider 发送
- **管理面（api）**：`api/src/application/http/realm_config/sms_routing.rs` — 地区路由配置 CRUD 与重叠校验、测试短信；持久化复用通用 realm_config 仓储（`infra/src/realm_config/`）
- **发送路径（api-auth）**：`api-auth/src/sms_otp.rs` — 验证码发送/验证经 `resolve_route` 解析目标通道；单号码发送预算按 `(realm, E.164)` 跨应用/用途/通道共享
- 场景测试 `api/src/tests/scenarios/sms_routing_i18n_scenarios.rs`、`support_phone_security_scenarios.rs`；demo 见 `demo/e2e/realm-admin/realm-admin-sms-{routing,config}-demo.e2e.ts`

## 缓存后端：可选移除 Redis（`infra/src/cache/`）

`CacheBackend`（`infra/src/cache/mod.rs`）是全部缓存/令牌存储的统一入口，两个变体：

- **`CacheBackend::Redis`（默认）** — 现有行为完全不变：原子性靠单条 Redis 命令或四个 Redis Function 库（`herald_rate_limit` / `herald_idempotency` / `herald_authentication` / `herald_device`，启动时 `FUNCTION LOAD REPLACE`）。
- **`CacheBackend::Memory`** — 进程内 moka 存储（`MemoryCacheStore`，entry API 保证单键原子；多键条件读写用 store 内的 flow lock 串行化，即 Redis 单线程函数执行的进程内等价物）。browser-token 家族轮换 / reauth / 设备流状态机在 memory 侧是 Lua 逻辑的 Rust 镜像（`infra/src/authentication/mod.rs`、`api-oauth/src/device_functions.rs`），共享契约测试用相同断言分别验证两个后端。

切换：配置文件加 `[cache] backend = "memory"`（缺省 `redis`；见 `api-base/src/config.rs::CacheConfig`）。memory 模式下不建立 Redis 连接、不加载 Function，`[redis]` 节可整个省略。

**memory 模式限制（选择前必读）**：状态仅存活于本进程——多实例间不共享、无持久化、重启即失、分布式锁退化为进程内锁。此外每个 `MemoryCacheStore` 实例有 **10 万条容量上限**：达到上限时 moka 会按使用频率**逐出未过期条目**（击穿"键存活至 TTL"语义）——限流计数器、OTP 尝试计数、TOTP 重放守卫等安全状态可能被提前清除（browser-token/reauth 各自持有独立实例，按各自条目数计）。Redis 模式无此限制。适合本地开发、测试与单实例轻量部署；生产多实例必须用 Redis。

**改动约定**：新代码一律走 `CacheBackend` 的语义化方法（get/set_ex/incr/check_rate_limit/set_if_absent/smembers/…），不得直接依赖 `redis::AsyncCommands` 或拼 Lua——例外仅限 `infra/src/cache/` 与 `infra/src/redis/` 内部。给抽象加新操作时必须同时给出 Redis 与 memory 两种实现及等价测试（限流窗口语义的验收样例见 `cache::memory_tests`）。

## 两类场景测试的选择

1. **schema 场景测试** — `api/src/tests/scenarios/`：用 axum `oneshot` 直接打 HTTP 路由（Bearer/表单体），在 `SchemaTestContext` 的 schema 隔离库上断言状态码、权限、隔离等 API 契约。按用户故事命名并在头注释引用故事 ID（如 US-RU-016）。验证后端路由行为/权限/领域规则时写在这里。
2. **SDK 集成测试** — `integration-tests/tests/sdk_*`：经 `herald_sdk::Client`（API Key 认证）打真实 API，验证 SDK 方法与 wire 契约。验证 SDK 暴露面（方法、参数、错误映射）时写在这里。

### 缓存后端测试

`api` 和 `test-support` 的 `SchemaTestContext` 默认每次 setup 随机选择一次 Redis 或 Memory（Moka），缓存、浏览器令牌和 reauth 使用同一后端。失败时在 `backend-test-output.log` 搜索 `SchemaTestContext test=`，同一行包含测试名、schema 和可直接用于复跑的 `TEST_CACHE_BACKEND=redis` 或 `TEST_CACHE_BACKEND=memory`。要查看成功用例的日志，追加 `--success-output immediate`。

在仓库根目录运行以下命令。共享契约始终分别执行 Redis 和 Memory 两组断言，覆盖限流、积分幂等、设备授权、reauth 以及浏览器和 MCP 令牌。环境变量只控制场景测试的后端选择。

```sh
uv run scripts/backend-test.py -- -p herald-infra -p herald-test-support cache_contract
TEST_CACHE_BACKEND=memory uv run scripts/backend-test.py -- test_scenario_device_verify_and_confirm_flow
TEST_CACHE_BACKEND=redis uv run scripts/backend-test.py -- test_scenario_device_verify_and_confirm_flow
```

## 其他入口

- 测试与脚本命令表：仓库根 `scripts/index.md`
