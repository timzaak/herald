# 审计日志

## 概述与范围

审计日志为 Realm Admin 提供本 Realm 内核心操作的事后追溯能力：系统自动采集并持久化记录核心操作事件，管理员在管理后台的审计日志页面按条件检索列表并查看详情。所有审计事件严格按 Realm 隔离。

审计覆盖的操作类别：

- **用户管理**：用户创建、更新、删除（`user.delete` 为双轨：管理员删除记入用户管理类别，用户自助注销记入合规类别——按类别筛选用户管理不会包含自助注销行，需按 action 跨类别检索）
- **RBAC 变更**：角色创建/更新/删除、权限定义创建/更新/删除、权限授予/撤销、角色分配/取消、权限拒绝（`rbac.permission_denied`）
- **Realm 管理**：Realm 创建、RBAC 初始化
- **认证事件**：用户登录、登出、登录失败、Passkey 注册/删除、Client App 切换（`auth.client_switch`）
- **合规事件**：用户协议/隐私政策同意（`agreement.consent`，每次同意动作记一条事件——一次登录/注册同时接受条款与隐私政策即为一条，details 保留各协议的类型与版本证据）、协议发布（`agreement.published`）、协议回退（`agreement.reverted`）、用户自助注销（`user.delete`，见用户管理条目的双轨说明）
- **OIDC 事件（oauth 类别）**：id_token 签发（`oidc.id_token_issue`，openid 授权流程的令牌交换成功时记录，记 oauth 类别而非认证类别）、签名密钥轮换（`oidc.signing_key_rotate`，admin realm 承载，经 ask-key 门控的内部轮换端点触发）
- **关键配置变更**：经通用 realm 配置管理的所有配置行写入/删除均记审计——支付 Provider（Stripe/Creem/Apple/Google/WeChat）记 `payment_config.update` / `payment_config.delete`，其余配置类型（SMTP/Resend、LDAP、Turnstile、注册策略等）记 `realm_config.update` / `realm_config.delete`；`totp_key` 仅删除可经 API 发生（见 `docs/prd/core/realm-settings.md`「API 相关约束」），记 `realm_config.delete`；白标草稿保存/丢弃、发布和恢复同样记 `realm_config.update/delete` 并在 details 标注生命周期操作；认证策略配置经专用端点写入时记专用事件（`passkey_config.update` / `totp_config.update` / `email_otp_config.update`）；OAuth Provider 配置记 `oauth_config.*`；自定义域名保存/清空记 `realm_config.update` 并在 details 标注配置类型与操作类型。Realm 档案（名称/描述）编辑不在审计范围

范围外：审计日志的导出功能（后续扩展）；保留策略和自动清理（后续扩展）；实时审计告警和通知；不可篡改保证（如区块链存证）；发票操作审计（发票状态变更历史由发票模块自行记录，含操作者信息）。

计费审计分层：支付 Provider 配置变更、支付回调（含重放拒绝 `payment.replay`）与 IAP 凭证提交/通知兑付（`iap.receipt_submit` / `iap.notification`）进入统一审计（见 `docs/prd/billing/wechat-support.md`「业务规则与状态」）；Stripe/IAP/Creem 的支付业务操作事件维持各自模块的独立追踪（可从现有数据推导操作者），不纳入统一审计。

前提依赖：审计日志按 Realm 隔离依赖 Realm 体系；操作者身份来自用户认证系统；查询访问由 RBAC 权限系统控制；审计事件持久化到数据库存储。

## 业务规则与状态

### 事件模型与记录

- 审计事件包含操作者标识、操作类型、目标对象（类型+ID）、Realm ID、操作结果、时间戳和变更详情
- 成功操作和失败操作尝试均须记录，失败事件标记操作结果为失败
- 审计事件采用统一模型，覆盖上述七类事件；事件写入仅限系统内部调用，不对外暴露
- 审计日志为只读资源，不提供修改或删除接口；事件持久化到数据库，服务重启后数据不丢失

### 查询与权限

- 审计日志查询由 `audit.view` 权限控制；内置 Realm Admin 与 Admin Realm 管理员默认持有该权限，自定义角色或 API Key 也可被显式授予（沿用同一权限语义）
- 审计日志严格按 Realm 隔离，不同 Realm 的管理员无法看到彼此的审计记录
- 筛选参数校验：category/action 非法筛选值返回 400，不静默忽略；认证方式只保存在事件 `details.method` 中，无独立 method 筛选参数

### 关键状态

- **新 Realm 空态**：新创建的 Realm 无审计记录时，查询返回空列表
- **操作失败记录**：权限不足、参数错误等失败操作同样产生审计事件，结果标记为失败

## 功能与验收

- 管理后台提供审计日志页面，对持 `audit.view` 的身份可见；页面以列表形式展示，默认按操作时间倒序排列，支持分页
- 提供事件类型、时间范围和操作者的筛选控件；点击单条记录可查看详情
- 核心操作（用户管理、RBAC 变更、Realm 管理、认证事件）在执行后均可在审计日志中查到对应记录
- 操作失败同样被记录并可查询
- 无数据时显示空状态提示

## API 相关约束

- 查询接口支持分页，按操作时间倒序返回；HTTP 与 MCP 审计查询均要求 `audit.view`
- 事件写入接口仅限系统内部调用，不对外暴露

## 参考资料

- 用户故事：US-AU-001～005（`docs/user-stories/core/audit.md`）
- 相关 PRD：`docs/prd/auth/permissions.md`（权限模型）、`docs/prd/core/realm-settings.md`（配置变更审计的事件来源）、`docs/prd/core/legal-consent-account-deletion.md`（合规事件来源）、`docs/prd/core/kickoff-user.md`（会话撤销审计）、`docs/prd/billing/wechat-support.md`（支付与 IAP 审计事件）
- 角色定义：`docs/user-stories/_roles.md`
