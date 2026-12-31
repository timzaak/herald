# SDK 资源管理

## 概述与范围

第三方服务端经 Herald SDK（Rust crate `herald-sdk` 与 Node 包 `herald-sdk`）以 API Key 认证调用外部 API（ext API），完成资源管理：Realm、用户、Client App 的创建与查询，向指定用户显式发放积分，组织管理封装，权限检查，HTTP 超时配置；Node SDK 另提供 webhook 验签辅助函数。后端 ext API 模块提供对应端点，SDK 方法保持既有风格（共享 Client 实例、统一错误类型）。

范围外：权限管理 SDK 方法（角色 CRUD、权限定义、策略管理等）；用户编辑、删除操作；Client App 编辑、删除、设置管理操作；Realm 编辑、删除、设置操作；前端页面变更；SDK 缓存策略变更。

前提依赖：现有 ext API 的 API Key 认证机制；既有 Realm、用户、Client App 领域服务；既有 SDK 的 Client 结构与错误处理模式。

## 业务规则与状态

### API Key 身份与授权模型

- API Key 只有一种身份语义，代表第三方服务端机器凭据；API Key 自身作为 Principal 参与授权，不按 Key 类型拆分，不携带 runtime/management scope，能力由 Principal 的角色和 role policy 决定。
- Realm 隔离：用户和 Client App 操作仅限 API Key 所属 Realm。
- Realm 创建特权：创建 Realm 需 API Key Principal 在 admin realm 具备 `realm.manage` 权限，普通 Realm 的 API Key 不可创建 Realm。
- 严格的目标资源等值边界：用户、Client App 等带目标 Realm 的操作要求 Principal 所属 Realm 与目标 Realm 严格相等。唯一的平台视图例外：Admin Realm Principal 持 `realm.view` 调用 Realm 列表时返回全平台列表，普通 Realm Principal 只返回自身 Realm；该例外只对 Realm 列表提供平台视图，不授权跨 Realm 修改用户或 Client App。
- Principal 绑定：API Key 以自身唯一标识作为 Principal ID，复用现有角色绑定机制。
- Client App 绑定的列表可见性收窄：绑定普通 Client App 的 Key 调用 ext API 的 Client App 列表（`clients.view`）时只返回其绑定的 App；未绑定或绑定内置 `admin-api-client` 的 Key 返回全量列表（见 `docs/prd/integration/api-key-roles.md`「业务规则与状态」）。
- 角色分配：API Key 的角色通过管理后台由 Realm Admin 分配（见 `docs/prd/integration/api-key-roles.md`「业务规则与状态」），API Key 不允许绑定内置角色；分配/替换同样受授予人权限层级守卫约束（授予人须持目标角色全部权限）。

### 积分发放

- 向指定用户显式发放积分，必须指定目标积分账户（bucket）：缺失或非法时以参数校验错误拒绝——多钱包模型下每笔发放必须落到显式账户。
- 发放原因必填且非空（审计字段，空白拒绝）；有效期可设，不设置为永久有效。
- 数量必须为正且不超过 1,000,000，越界以参数校验错误拒绝。
- 发放需要 API Key Principal 具备 `points.manage` 权限（与 SDK 消费同一权限点）；跨 Realm 目标用户被拒绝。

### 权限检查

- 权限检查可区分拒绝原因：令牌不可用（不存在、失效或跨 Realm）附带错误码，规则未命中不带错误码；规则数组缺失或为空是请求错误，不得被当作「全部允许」。行为语义见 `docs/prd/auth/permissions.md`「业务规则与状态」；单次请求规则数上限与错误码枚举以 OpenAPI 与文档站为准。

### ext API 输入校验

- Realm name：3-50 字符；Realm admin email：非空且符合邮箱格式；Realm admin password：8–100 字符；ext API 创建用户的 email：非空且符合邮箱格式；用户密码：8–100 字符；Client App name：非空；Client App redirect_uris 必填（例外：启用 Device Code Grant 的 Client App 允许为空——device flow 无回调）。越界或缺失以参数校验错误拒绝。
- 跨 Realm 操作被拒绝时返回权限不足错误，对所有 Realm 一致生效，admin realm 的 Principal 无豁免。

## 功能与验收

- SDK 提供 Realm 管理方法（创建、列表、详情）、用户管理方法（创建、列表、详情）、Client App 管理方法（创建、列表、详情）；方法命名、错误处理、参数模式与既有方法风格一致。
- SDK 积分发放方法可用：指定用户、显式积分账户、必填原因、可选有效期、数量 1～1,000,000；非法输入得到明确校验错误。
- SDK 提供组织（Organization）管理封装：组织的创建与删除、成员的新增或更新/移除/查询（含分页）、组织级权限判定、查询用户所属组织（含分页）。本 PRD 仅承载「SDK 提供该封装」这一事实；调用方的权限与约束、成员托管与判定的业务规则见 `docs/prd/auth/org-authorization.md`「业务规则与状态」。
- 权限检查 SDK 方法可区分「令牌不可用」与「无权限」两类拒绝；空规则数组作为请求错误处理。
- SDK 支持配置 HTTP 超时（Rust `with_http_timeout`、Node `withHttpTimeout`），对经同一客户端发出的所有请求生效，超时以可识别的超时错误返回；未配置时沿用底层 HTTP 客户端默认行为。
- Node SDK 提供 webhook 验签辅助函数（原始请求体签名校验、时间戳容差、轮换期多密钥），属客户端便利，不调用 Herald 接口；验签契约见 `docs/prd/integration/webhook-event-push.md`「业务规则与状态」。
- 所有 ext 端点使用 API Key 认证并遵循 Realm 隔离：目标用户与 Client App 操作只能作用于 API Key 所属 Realm；Realm 列表按平台视图例外过滤；所有资源管理端点要求 API Key Principal 具备对应 RBAC 权限；Realm 创建需额外校验 admin realm + `realm.manage`。

## API 相关约束

- 能力边界：Realm——创建（返回 Realm ID 和基本信息）、列表、详情；用户——创建（返回用户 ID 和状态）、列表、详情（限本 Realm，无跨 Realm 例外），创建检查 `users.create`、列表/详情检查 `users.view`（`users.manage` 经 action 层级同样覆盖两者，但对 API Key 角色仅授予 `users.create` 是最小授权，见 `docs/prd/core/users.md`「业务规则与状态」）；Client App——创建（Client Secret 仅创建时返回）、列表、详情（限本 Realm，无跨 Realm 例外）。
- 分页：用户列表支持分页（1-based 页码，默认页大小 20、上限 100）；Realm 列表与 Client App 列表当前返回全量数据。
- 积分交易查询：ext 端点支持单笔交易查询与按外部引用号查单笔交易，能力定义归积分 PRD（见 `docs/prd/billing/points.md`「业务规则与状态」），不在此重复。
- SDK 包差异：webhook 验签辅助函数仅 Node SDK 提供，Rust SDK 无对应物。
- 错误码枚举与详细接口契约以 OpenAPI 与文档站为准。

## 参考资料

- 用户故事：US-TP-012～014、US-TP-017（`docs/user-stories/integration/sdk.md`）
- 相关 PRD：`docs/prd/auth/oauth.md`、`docs/prd/core/realm.md`（Realm 管理）、`docs/prd/core/users.md`（用户管理）、`docs/prd/integration/client-app.md`（Client App 管理）、`docs/prd/integration/api-key-roles.md`（API Key 角色绑定）、`docs/prd/auth/org-authorization.md`（组织授权的业务规则）、`docs/prd/auth/permissions.md`（权限检查与拒绝原因语义）、`docs/prd/integration/webhook-event-push.md`（出站 webhook 事件与验签契约）、`docs/prd/billing/points.md`（积分发放与查询）
