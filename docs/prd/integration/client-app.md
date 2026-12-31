# Client App 管理

## 概述与范围

Realm Admin 在管理台管理本 Realm 的 Client App：列表浏览，创建（含 Basic、Redirect URIs、Security、Appearance 四类配置，支持自定义 client_id）、编辑、删除；配置 OAuth 2.0 接入（回调地址、client_secret、启用状态）、浏览器 token 生命周期、人机验证（Turnstile）与应用外观（图标）。Client App 是 OAuth 授权、浏览器 token、API Key 作用域边界、身份流程回跳与允许来源的配置宿主。

Client App 的列表/详情/编辑/删除等管理端 CRUD 未单列用户故事，由配置管理用户故事与本 PRD 的业务规则承载；US-TP-001～004 属 OAuth 授权流故事（见 `docs/prd/auth/oauth.md`「参考资料」）。

范围外：Client App 作用域管理（无 OAuth 2.0 scope 管理功能）、Client App 访问日志、Client App 使用统计、Client App 模板功能、批量导入/导出 Client App、内置 API Key Client App 管理（由系统自动创建和维护，见 `docs/prd/integration/api-key-roles.md`）。

前提依赖：用户认证系统（登录与会话管理）；权限管理系统（Realm Admin 权限检查）；Realm 系统（Client App 属于 Realm 级别）；OAuth 2.0 授权流程。

## 业务规则与状态

### 标识与凭证

- Client App 属于 Realm 级别，所有操作受 Realm 隔离
- 双 ID 系统：`id` 为内部主键（用于数据关联与授权策略关联）；`client_id` 为外部标识符，创建后不可修改，仅允许 ASCII 字母数字、连字符和下划线，3-36 字符
- Client Secret 由系统自动生成，仅在创建/重新生成时返回一次，不在列表和详情查询中返回
- Redirect URIs：一旦提交列表就至少包含一个有效 URL；禁止 `javascript:` 协议与协议相对 URL；创建时可暂不提供，纯 Device Code Client 可在创建时提交空列表
- `device_code_grant_enabled` 控制是否启用 Device Code Grant 流程，默认关闭；启用后该 Client App 可参与 Device Code 授权流程
- 管理端创建允许自定义 `client_id`；外部 API 创建 Client App 时 `client_id` 由系统自动生成，不允许自定义

### 生命周期

- 删除 Client App 需要二次确认；删除前必须不存在绑定 API Key，存在绑定时拒绝删除——不得因删除把 App 级 Key 转成 Realm 级空绑定（未绑定仅兼容历史数据）
- 禁用 Client App 会使绑定到该 App 的 API Key 在外部 API 认证中不可用，同时实时吊销该 App 名下全部浏览器 token 家族（已登录会话立即失效）；删除 Client App 时同样吊销
- 浏览器 token 的 refresh 绝对上限策略在 token 家族签发时固化，后续配置修改只影响新签发的 token 家族
- Client App 会话 Cookie 的初始有效期可配置；续期后的有效期可配置，未设置表示不允许续期

### 人机验证（Turnstile）

- Turnstile 配置（启用开关、site_key、secret_key）归属 Client App 级；未认证身份端点（注册/登录/找回密码/重置密码/邮箱验证/邮箱验证码登录）的人机验证按当前请求绑定的 Client App 的配置执行，未启用 Turnstile 的 Client App 不强制人机验证（归属口径与 Realm Settings、自建用户 UI 同步，见 `docs/prd/core/realm-settings.md`「业务规则与状态」）
- Turnstile secret_key 属敏感凭证，读取 Client App 详情时不返回；仅在创建/编辑时接受明文

### 内置应用保护

- 内置第一方 Client App 不允许被删除：`admin-web-console`（管理控制台）与用户账户中心 Client App（`user-account-center`）；二者的 `client_id` 同时受保留字保护，新建 Client App 不得占用——防止内置管理/用户入口不可用
- 内置 API Key Client App（`admin-api-client`）与内置 MCP 公共客户端（`herald-mcp`）同样不允许被删除（请求被拒绝）：二者仅在 Realm 创建时播种（播种与默认启停的唯一权威定义见 `docs/prd/core/realm.md`「业务规则与状态」）、无自动重建路径——删除 `admin-api-client` 后该 Realm 的 API Key 将失去内置绑定宿主，删除 `herald-mcp` 后该 Realm 将失去 MCP 接入宿主（禁用才是关闭 MCP 接入的受支持方式，见 `docs/prd/integration/mcp-server.md`「业务规则与状态」）

### 浏览器 token 会话模型

- 刷新与旋转：access token 过期后，前端用 refresh token 换发新的 access token 和新的 refresh token，旧 refresh token 立即作废；刷新由集成方前端持有 refresh token 并主动发起，后端负责旋转、复用检测与绝对上限判定
- 复用检测：已作废的旧 refresh token 被再次使用时视为泄露信号，吊销整个 token 家族，要求重新登录
- 绝对上限：refresh token 到达配置的绝对上限后拒绝刷新，要求重新登录
- 典型策略：严格场景（如银行应用）用较短的绝对上限；宽松场景（如企业工具）用较长的绝对上限（最长 90 天）

## 功能与验收

- Client App 全部 CRUD 操作可正常执行；页面入口位于管理后台左侧导航 Client Apps 菜单，关键路径为列表浏览 → 创建/编辑 → 配置 OAuth 与会话 → 管理 Secret
- 创建表单按 Basic、Redirect URIs、Security、Appearance 分区；编辑模式下 Client ID 只读，提供重新生成 Secret 入口；删除操作需二次确认
- Client Secret 仅在创建/重新生成时展示一次
- 浏览器 token 生命周期按旋转 refresh token 模型执行（刷新换发、复用检测吊销、绝对上限）
- URL 安全验证生效：拒绝 `javascript:` 协议和协议相对 URL
- 所有操作遵守 Realm 隔离原则
- 作为 API Key 作用域时，普通 Client App 只能授权其自身资源；`admin-api-client` 是系统内置的 Realm 级 API Key 作用域

## API 相关约束

- 接口能力范围：Client App 的创建、查询列表、查询详情、更新、删除，以及 OAuth 2.0 和会话配置管理
- 访问控制：所有操作需 Realm Admin 权限，遵守 Realm 隔离原则
- 外部 API 通过 API Key 认证向第三方提供 Client App 的创建、列表和详情查询；创建时 `client_id` 由系统自动生成，不允许自定义
- 详细接口契约、认证方式和错误模型下沉到技术设计文档

## 参考资料

- 用户故事：US-TP-005（`docs/user-stories/auth/third-party-app.md`）；US-TP-008～011（`docs/user-stories/auth/client-app-settings.md`）
- 相关 PRD：`docs/prd/integration/api-key-roles.md`（API Key 角色绑定）、`docs/prd/auth/oauth.md`（OAuth 2.0）、`docs/prd/core/realm.md`（内置客户端基线）、`docs/prd/core/realm-settings.md`（人机验证配置归属）、`docs/prd/integration/mcp-server.md`（内置 MCP 公共客户端）、`docs/prd/integration/custom-user-ui.md`（允许来源与身份流程回跳）
