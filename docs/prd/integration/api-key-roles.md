# API Key 角色绑定

## 概述与范围

Realm Admin 在管理台为 API Key 分配自定义角色，使第三方服务端凭 API Key 调用外部 API 时具备所需权限：API Key 列表展示角色与所属 Client App，支持创建时绑定角色与 Client App，角色管理对话框即时生效。API Key 角色分配复用用户角色分配的同一权限模型与交互模式（组件与交互一致）。

每个 Realm 拥有一个内置 API Key Client App（`admin-api-client`），其播种与默认启停遵循 Realm 初始化的内置客户端基线（唯一权威定义见 `docs/prd/core/realm.md`「业务规则与状态」）。

范围外：API Key 粒度的 scope/permission 直接绑定（一律走 RBAC 角色中转）、SDK 变更、新的数据存储结构。

前提依赖：RBAC 角色体系（见 `docs/prd/auth/permissions.md`）；Client App 体系（见 `docs/prd/integration/client-app.md`）；用户角色分配的既有权限模型与前端组件。

## 业务规则与状态

### 角色分配

- 分配与替换角色需 `roles.manage` 权限（与用户角色分配一致）；查看角色需 `api_keys.view` 权限
- 授予人权限层级守卫（防提权，与用户角色分配同一约束）：经管理端为 API Key 分配/替换角色时，授予人必须持有目标角色的全部权限（逐条 role policy 校验），否则拒绝——持 `roles.manage` 但不持目标角色权限的调用方无法借 API Key 角色替换提权
- API Key 不允许绑定内置角色，仅可绑定自定义角色
- 创建 API Key 时可通过 `role_ids` 绑定角色（上限 20 个，超出校验失败），创建成功后自动绑定所选角色
- 角色替换采用 last-write-wins 语义（与用户角色分配一致）；不使用乐观锁，前端通过 invalidate 缓存保证 UI 最终一致
- 角色变更后权限缓存立即失效，外部 API 权限即时生效

### Client App 绑定

- 创建 API Key 必须显式指定所属 Client App，省略时请求被拒绝；指向本 Realm 不存在的 Client App 时同样拒绝。未绑定 Client App 的存量 Key 在认证语义上视为 Realm 级作用域，仅兼容历史数据，新建不可产生此类绑定
- 绑定内置 `admin-api-client` 的 API Key 保持 Realm 级外部 API 访问范围；内置 `admin-api-client` 在 Realm 播种时默认停用（opt-in），管理员显式开启后其名下 Key 方可认证
- 绑定普通 Client App 的 API Key 只能访问该 Client App 的订阅、套餐分配、积分消费和权限检查上下文，访问其他 Client App 资源时返回权限不足；该绑定同时收窄外部 API 的 Client App 列表可见性——即便持有 `clients.view`，列表也只返回其绑定的 App（未绑定或绑定内置 `admin-api-client` 的 Key 返回全量列表）
- API Key 认证路径受关联 Client App 启用状态影响：Client App 禁用时其下所有 API Key 均不可用；禁用单个 API Key 只更新该 Key 自身状态，不影响内置 Client App

### 关键状态与异常

- 创建 API Key 时角色绑定失败不回滚创建：仍展示明文 Key，提示用户稍后手动管理角色
- 无 `roles.manage` 权限时角色管理入口隐藏，角色 badge 仍可见（由 `api_keys.view` 控制）；创建表单的角色选择区同样仅对持 `roles.manage` 的用户显示，创建 API Key 本身仍由 `api_keys.manage` 控制

## 功能与验收

- API Key 列表每行显示已分配角色 badge（超过 2 个折叠为「+N more」）与绑定的 Client App 名称；「Roles」操作按钮打开角色管理对话框（查看、分配、清除角色，即时保存、无确认按钮），交互模式与用户角色分配一致
- 创建 API Key 表单提供 Client App 选择器（必选）与可选角色选择器，创建成功后自动绑定所选角色；绑定的 Client App 被禁用时列表行内显示醒目告警（该 Key 无法认证）
- API Key 更新（名称、启用状态、过期时间）、删除、密钥轮换可用：轮换生成新密钥、旧密钥随即失效，新明文仅返回一次
- 角色变更后外部 API 权限立即生效
- 绑定普通 Client App 的 API Key 不能访问其他 Client App 的订阅、套餐分配、积分消费和权限检查上下文
- 现有用户角色分配功能不受影响；现有 API Key 列表的分页和筛选行为不受影响

## API 相关约束

- 角色查询与替换使用管理后台的第一方浏览器 token 凭证（`admin-web-console`），不接受 API Key 认证；读操作检查 `api_keys.view`，写操作检查 `roles.manage`
- Realm 隔离：只能操作当前 Realm 下的 API Key；创建时提供的 Client App 必须属于当前 Realm
- 外部 API 对绑定普通 Client App 的 API Key 强制目标 Client App 等于其绑定 Client App；Client App 列表可见性按绑定收窄（见上文「Client App 绑定」）

## 参考资料

- 用户故事：US-RA-006、US-RA-016～018（`docs/user-stories/core/realm-admin.md`）；US-TP-012～014（`docs/user-stories/integration/sdk.md`）
- 相关 PRD：`docs/prd/auth/permissions.md`（权限管理）、`docs/prd/integration/sdk.md`（SDK 资源管理）、`docs/prd/integration/client-app.md`（Client App 管理）、`docs/prd/core/realm.md`（内置客户端基线）
