# Realm 管理

## 概述与范围

Herald 的多租户基座：每个 Realm 拥有独立的数据、权限与 UI 界面，认证身份与 Token 严格绑定单一 realm，通过 URL 中的 realm 路径（`/$realmId/*`）确定上下文并访问特定 Realm 的页面。Admin Realm 管理员可以创建 Realm、查看平台 Realm 列表并切换到其他 Realm 验证配置；Realm Admin 管理本 Realm 的用户与配置，可编辑本 Realm 的名称与描述（Realm ID 不可修改）。

范围外：Realm 删除功能（删除会导致数据孤立和一致性问题，不支持，也不提供级联删除）；Realm 列表独立管理页面（通过管理后台入口访问）。

前提依赖：用户认证系统（登录和会话管理）；权限管理系统（基于 Realm 的 `resource.action` 权限检查）；RBAC 基础设施（Realm 创建时自动初始化默认角色、权限和策略）。

## 业务规则与状态

### 角色与权限

- **主管理员（Admin Realm 管理员）**：可以创建新的 realm（需 `realm.manage` 权限）；完全管理 admin realm；不能直接管理其他 realm 的内部资源；不能删除 realm
- **次管理员（Realm Admin）**：管理特定 realm 的用户和配置；可编辑本 realm 的名称和描述；不能删除 realm。创建 realm 时指定的管理员用户自动成为该 realm 的管理员
- **普通用户（Realm User）**：只能访问被授权的 realm，在所属 realm 中进行被授权的操作；不能管理 realm 设置

### 权限要求

- **查看 Realm 列表**：需要当前身份所在 Realm 的 `realm.view` 权限；Admin Realm 身份返回平台列表，其他 Realm 身份经结果过滤仅返回自身 Realm
- **查看自己 Realm 详情**：无需权限（登录即可查看）
- **切换 Realm**：认证身份与 Token 严格绑定单一 realm，访问目标 realm 时按「身份 realm == 目标 realm」等值校验，无用户-realm 关联切换检查（这是比「切换检查」更强的隔离）
- **创建 Realm**（已登录管理员通道）：需要 Admin Realm 的 `realm.manage` 权限；未登录访客的自助公开开通通道见 `docs/prd/core/realm-create.md`，不经本权限点
- **查看其他 Realm**：需要 Admin Realm 的 `realm.manage` 权限（普通 Realm Admin 只能查看自己 Realm）
- **编辑 Realm**：仅可编辑自己 Realm 的元数据，需要 `settings.manage` 权限（即使 Admin Realm 管理员也不能编辑其他 Realm 的元数据）
- **删除 Realm**：不提供该功能
- **导航可见性**：非 Admin Realm 管理员（无 `realm.manage` 权限）看不到 "Realms" 菜单项；直接访问 URL 时返回权限不足提示

### Realm ID 与名称

- Realm ID 仅字母数字、连字符（`-`）和下划线（`_`），必须以字母或数字开头，3-36 个字符；全局唯一
- 保留词禁止使用：`admin`、`system`、`api`、`www` 等（不区分大小写）
- Realm ID 创建后不可修改；可不指定，留空时由系统自动生成
- Realm 名称必填，长度 3-50 个字符；管理通道创建与自助开通（realm-create）通道一致适用

### Realm 创建初始化

- 创建 realm 时必须指定管理员用户的 email 和 password
- 自动级联创建四个内置客户端应用，统一设置浏览器 refresh 绝对上限 30 天。本清单是内置客户端全集与其默认启停的唯一权威定义点：
  - `admin-web-console`——管理控制台，默认启用
  - `admin-api-client`——API Key 认证宿主，默认停用（租户管理员显式开启后其名下 Key 方可认证，见 `docs/prd/integration/api-key-roles.md`）
  - `user-account-center`——终端用户个人中心，默认启用
  - `herald-mcp`——内置 MCP 公共客户端（PKCE-only），默认停用（agent 接入 opt-in，见 `docs/prd/integration/mcp-server.md`）
- 自动初始化注册配置（注册默认关闭）
- 自动创建管理员用户并分配 `realm-admin` 角色；管理员用户状态自动设为 Normal（已验证），可立即登录
- 自动初始化默认 RBAC：角色定义（`realm-admin`、`user`）、权限定义、角色权限关联和 RBAC 策略（详细默认角色和权限说明见 `docs/prd/auth/permissions.md`）
- 任何初始化步骤失败（注册配置、客户端创建、RBAC 初始化、管理员用户创建等）时创建失败返回错误，已创建的部分数据可能残留（已知限制，Realm 不支持删除）

### 关键状态与异常

- **权限隔离**：Realm 级别的数据隔离，用户只能访问被授权的 realm 资源；后端验证用户是否有权访问目标 Realm 的资源，未授权时拒绝访问
- **列表按身份过滤**：Realm 列表接口按请求者身份过滤——非 admin realm 身份仅能看到自己有访问权的 realm；仅 Admin Realm 身份列出全部 realm（平台管理设计）
- **Admin Realm 管理员边界**：创建 Realm 后不能直接切换到新 Realm 的内部资源，需使用该 Realm 的管理员账号登录

## 功能与验收

- Admin Realm 管理员能够成功创建新 Realm，创建后新 Realm 自动包含默认角色、权限、策略、四个内置客户端应用和管理员用户（状态为已验证）
- 创建的 Realm 管理员能够登录并访问自己 Realm 的管理功能
- Realm Admin 只能访问自己 Realm 的资源，访问其他 Realm 资源时被拒绝
- Realm 列表支持分页、排序和搜索，正确显示所有 Realm 信息
- 非 Admin Realm 用户无法看到或访问 Realm 管理功能
- Realm 创建失败时（如 ID 冲突、格式错误、保留词冲突）显示明确的验证错误
- Admin Realm 管理员通过左侧导航 "Realms" 菜单进入 Realm 管理页面；"Create Realm" 按钮弹出对话框填写 Realm ID（可选）、名称（必填）、管理员 email（必填）、管理员密码（必填），前端验证 ID 格式和唯一性后提交；创建成功显示提示、自动刷新列表、可选自动切换到新创建的 realm
- 列表展示所有 Realm（Realm ID、名称、创建时间、更新时间）；详情页可编辑名称和描述，Realm ID 只读不可修改
- 不同角色看到的操作入口和数据范围保持一致；直接访问无权限的 URL 时显示权限不足提示或重定向

## API 相关约束

- 第三方 API Key 通道：Realm 创建与列表查询同时经第三方 API Key 通道开放，权限语义与管理通道一致（创建需 admin realm 的 `realm.manage`，列表查询需 `realm.view`）；经该通道创建时不接受调用方指定 Realm ID，由服务端生成
- API Key 扩展面提供单个 Realm 的读取能力，需要 `realm.view`，仅能读取 Key 所属 Realm；不提供跨 Realm 超管豁免
- 敏感操作（如创建 Realm 时传入管理员密码）需遵循安全传输和存储要求
- 详细接口契约、验证规则和错误模型在技术设计文档中维护

## 参考资料

- 用户故事：US-AR-001～005（`docs/user-stories/core/admin-realm.md`）；US-RA-001（`docs/user-stories/core/realm-admin.md`）
- 相关 PRD：`docs/prd/core/realm-settings.md`、`docs/prd/core/users.md`、`docs/prd/core/realm-create.md`（自助开通通道）、`docs/prd/auth/permissions.md`、`docs/prd/auth/oauth.md`、`docs/prd/integration/client-app.md`（双 ID 系统与内置客户端）、`docs/prd/integration/api-key-roles.md`、`docs/prd/integration/mcp-server.md`
