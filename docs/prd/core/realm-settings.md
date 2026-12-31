# Realm Settings 产品需求文档 (PRD)

**创建时间**: 2025-01-05
**优先级**: P0

---

## 1. 相关用户故事

> 详细故事与验收标准请查看 `docs/user-stories/` 中对应文档。

| US-ID | 标题 | 优先级 | 来源 |
|-------|------|--------|------|
| US-RA-013 | 配置 Realm 邮件服务 | P0 | `docs/user-stories/core/realm-admin.md` |
| US-RA-014 | 发送测试邮件 | P1 | `docs/user-stories/core/realm-admin.md` |
| US-RA-015 | 邮件依赖功能开关前置验证 | P0 | `docs/user-stories/core/realm-admin.md` |
| US-WE-002 | 管理员配置 welcome 邮件开关与回复邮箱 | P0 | `docs/user-stories/core/welcome-email.md` |

---

## 2. 范围界定

### 2.1 包含功能

- Realm Config 管理（Registration、Email、TOTP、TotpKey；Creem、Stripe 与 Turnstile 仅遗留兼容，见 §7）
- OAuth Provider 配置管理（独立系统，不在 Realm Config 中管理）
- Email 邮件服务配置（Per-Realm，支持 Resend / SMTP）
- 邮件依赖功能开关前置验证
- 自助开通 welcome 邮件配置（仅 admin realm：发送开关 + 运营者回复邮箱）
- 前端 Settings 页面（多 Tab 布局）
- 配置项批量更新（batch_upsert）和删除（delete）
- 测试邮件发送（含速率限制）

### 2.2 不包含功能 (Out of Scope)

- 端到端测试
- 配置模板功能（无预定义配置模板）
- 会话配置、密码策略配置（计划中，当前代码中无对应 config_key）
- `default_user_status` 字段（计划中，当前代码中无此字段）

### 2.3 依赖项

- **Realm 系统** — Config 属于 Realm 级别，依赖 Realm 基础设施
- **权限管理系统** — Realm Admin 权限检查
- **OAuth Provider 系统** — OAuth Provider 配置管理

---

## 4. 业务规则与状态

### 4.1 业务规则

- **Realm 隔离**：所有配置项属于 Realm 级别，不同 Realm 的配置相互独立
- **权限要求**：按权限判定而非角色硬编码——查看需 `settings.view`、修改需 `settings.manage`（Realm Admin 角色默认持有这些权限，被显式授予相应权限的委托管理员亦可操作）
- **敏感信息脱敏**：密码、密钥类字段（Resend API Key、SMTP 密码等）在展示时必须脱敏（读取时 is_secret=true 的 config_value 返回 null，仅在写入时接受明文），编辑时才暴露为输入框
- **邮件配置完整性定义**：provider + from_address + 对应 provider 的必填字段均已填写（`is_email_configured` 不检查 enabled 标志，仅检查字段非空——即使用户禁用了某个邮件配置项，只要字段非空仍视为已配置）
- **功能开关前置验证**：`require_email_verification` 开关仅在邮件配置完整时可开启；未配置邮件时，该开关显示为禁用状态，提示 "Email verification requires email configuration"
- **OAuth 配置独立**：OAuth Provider 有独立配置系统，不在 Realm Config 中管理
- **Registration 配置**：管理用户注册策略，包括是否开放注册（enabled）、是否需要邮箱验证（require_email_verification）、允许的邮箱域名（allowed_domains）、是否拦截一次性邮箱域名（block_disposable_domains）。`allowed_domains` 为空时不限制；非空时按标准化后的邮箱域名做不区分大小写的精确匹配，不把子域自动视为父域命中。`block_disposable_domains` 默认关闭（缺省行或非 true 值均视为关），开启后按与 `allowed_domains` 相同的精确匹配语义比对后端内置的一次性邮箱域名列表（CC0 上游列表不入库，构建期由 api-base 的 build.rs 从钉定上游 commit 拉取并做 sha256 校验后编译进二进制，见 `backend/api-base/build.rs`）；该检查在 `allowed_domains` 之后独立执行，deny 优先——即使域名被 allowlist 显式允许，开启拦截时仍拒绝。两者均覆盖密码注册、Email OTP 自动注册及 OAuth/One Tap 等首次自动建号（各入口复用其现有域名拒绝响应，不引入新错误码），已存在账号的登录不受影响，且不经 public config 端点暴露
- **开启注册的默认协议拦截**：将 Registration 的 `enabled` 从关闭切换为开启时，若本 realm 的用户协议或隐私政策仍使用平台默认模板（未自定义），该次保存被拦截，须管理员确认后方可开启；仅拦截关闭→开启的转变，协议已自定义、或注册本就处于开启状态的保存不受影响；本 Realm 的法律协议同意开关处于关闭状态（内部部署模式，见 [legal-consent-account-deletion.md](legal-consent-account-deletion.md) 租户级开关规则）时该拦截不适用——关闭模式下注册入口本就不收集协议同意
- **config_type 枚举强校验**：HTTP 写路径（单个 upsert、批量 batch_upsert、删除 delete）对未知 config_type 一律返回 400
- **审计要求**：关键配置变更应记录审计日志
- **测试邮件速率限制**：同一 realm + 用户组合限制 3 次 / 60 秒，超限返回 429

**自助开通 welcome 邮件**（规则唯一定义点；触发时机见 [realm-create.md](realm-create.md) §4.1）

- **平台级归属**：welcome 邮件配置为 admin realm 独有，含发送开关与运营者回复邮箱两个配置项；读取与更新复用 Realm Settings 配置管理端点，按上方权限要求授权。非 admin realm 经通用 configs API 对该类型的写与删一律 400 拒绝——signup 流程只从 admin realm 读取该配置，其他 realm 的同类型配置行只会是无效脏数据
- **开关读取 fail-closed**：开关行缺失、被停用或值不被识别为开启时一律视为关闭；与平台自助开通开关相互独立，互不读取
- **默认值**：代码缺省为关闭（开关行缺失）；服务启动时幂等地为 admin realm 种子一行「开启」的开关配置（已存在则不覆盖管理员的选择），全新部署因此默认开启（DEC-realm-settings-002）
- **触发范围**：仅在平台自助开通注册成功后，向注册邮箱发送一封 welcome 邮件；管理员建户、普通注册、第三方登录自动建号等其他建户路径不发送。配置变更只影响之后的开通，不补发、不撤回已发送邮件（DEC-realm-settings-001）
- **发送不改变开通结果**：welcome 邮件是 best-effort 副作用——开关判定、邮件通道判定、控制台地址解析与发送均在开通响应之外执行，任一步失败只留日志，不阻塞、不回滚开通，也不向注册者暴露错误（DEC-realm-settings-001）
- **发送前置**：admin realm 未配置可用的邮件服务时跳过发送；welcome 开关的写入不以邮件服务已配置为前提，不受上方「功能开关前置验证」约束（DEC-realm-settings-003）
- **运营者回复邮箱**：可选；须为可解析的邮箱地址，服务端校验为权威，非法值写入被 400 拒绝。已配置时作为 welcome 邮件的 Reply-To 头并渲染为邮件正文中的联系邮箱；未配置时邮件不带 Reply-To 头。空值不可写入——清空即删除该配置项（DEC-realm-settings-004）
- **邮件内容与通道**：按开通请求的界面语言渲染（缺省英文，语言规则唯一定义点见 [email-enhance.md](email-enhance.md) §4.1），经 admin realm 的邮件通道与模板存储发送（运营者可用 `welcome` 模板覆盖），默认包含 realm 标识、管理控制台入口与快速上手指引（DEC-realm-settings-005）

### 4.2 关键状态与异常

- **未配置邮件 + 尝试开启邮箱验证**：开关禁用，显示提示信息，阻止开启
- **Provider 切换**：切换邮件 Provider 时，隐藏/显示对应字段（Resend 显示 API Key；SMTP 显示 Host/Port/Username/Password）
- **测试邮件**：保存配置后可通过 "Send Test Email" 验证配置正确性，速率限制 3 次/60 秒
- **Registration 键名统一**：注册开关使用 `config_key = "enabled"`，创建 Realm、查询注册状态和 public config 均使用同一键名。
- **welcome 邮件开关关闭 / 邮件服务未配置 / 发送失败**：自助开通照常成功，注册者无任何可见差异；后两种情况仅记录日志
- **welcome 回复邮箱被清空**：删除该配置项，之后的 welcome 邮件不带 Reply-To 头
- **welcome 回复邮箱格式错误**：保存被拒（前端即时提示，服务端 400 兜底），不落任何配置项

> **计划中功能**：以下功能当前代码无实现，属未来扩展：
> - 密码策略配置（最小长度、大小写、数字、特殊字符要求）：`password_min_length`、`require_uppercase`、`require_lowercase`、`require_numbers`、`require_special_chars` 在 ConfigType::Registration 的代码注释中明确声明为 NOT consumed by any reader——密码规则由用户服务执行，不经该配置类型配置（前端密码强度规则为硬编码常量，不从 Realm Config 读取）；实际被读取的 Registration 键仅为 `enabled`、`require_email_verification`、`allowed_domains`、`block_disposable_domains`
> - `default_user_status`（Registration 配置中新用户默认状态，取值范围 0-3）：当前代码中无此字段，未来可能作为 Registration 类型的 config_key 新增

---

## 5. 验收目标

- Realm Admin 能通过 Settings 页面成功配置 Registration、Email 各项参数
- 邮件服务配置保存后，可通过测试邮件功能验证配置正确性
- 未配置邮件时，邮箱验证开关处于禁用状态并有明确提示
- 敏感字段在页面展示时脱敏，仅在编辑时可见
- 不同 Realm 的配置相互隔离
- 支持批量更新配置（batch_upsert）和删除单个配置项
- 测试邮件受速率限制保护
- Admin Realm 管理员可在 Settings 页开启 / 关闭 welcome 邮件并设置或清空运营者回复邮箱，保存后持久化；不持有 `settings.manage` 的账号无法修改（US-WE-002）
- 自助开通成功后，注册者收到一封可回复至运营者联系邮箱的 welcome 邮件；开关关闭、邮件服务未配置或发送失败时，开通结果与体验不受任何影响（US-WE-001）

---

## 6. 边界与约束

**适用性**: 适用（API 与前端/交互边界合并陈述）

**API / 集成边界:**

- 接口能力范围：Realm Config 的查询、单个 Upsert、批量 Upsert（batch_upsert）、删除（delete），涵盖 registration、email、totp、totp_key、passkey、white_label、custom_domain、ldap、email_otp、platform_signup、welcome_email、stripe、creem、apple、google、wechat、invoice_policy、turnstile 配置类型（以 ConfigType 枚举为准），以及 OAuth Provider 的独立配置管理。`turnstile` 配置类型仅保留遗留兼容，不再承载有效配置（见 §7）。**例外类型两种：`custom_domain` 与 `white_label`——通用 configs API 对这两类仅放行查询，全部写路径（单个/批量 Upsert、删除）一律 400 拒绝**：`custom_domain` 的写会绕过专用 custom-domain 端点对 `custom_domain_mapping` 耦合表的同步维护（见 realm-custom-domain.md §2.3）；`white_label` 的写会绕过专用白标端点对品牌值（CSS 注入、URL 加载等）的校验直接把未校验值发布给第三方登录 UI，且通用 DELETE 可清除已发布品牌配置或 `previous_settings` 恢复快照、绕过草稿/发布/恢复生命周期（见 ui-custom.md §6）。因此这两类行的写与删必须走各自的专用端点。**第三类写拒绝：`platform_signup` 与 `welcome_email` 仅对 admin realm 有效**——自助开通开关只从 admin realm 读取（见 realm-create PRD），welcome 邮件配置同理（见 §4.1）；非 admin realm 经通用 configs API 对这两个类型的写与删一律 400 拒绝，避免产生无人读取的脏数据。**第四类写拒绝：`totp_key` 的 Upsert（单个/批量）一律 400 拒绝**——keystore 行由 TOTP 密钥服务自动供给（首次启用/验证 TOTP 时 get-or-create，加密形态见 totp.md §4.1），经 API 写入可产生不可解封或元数据畸形的行、导致该 Realm 全部 TOTP 操作失败；DELETE 保留为运维通道但属破坏性重置：删除后服务在下次使用时重建的是新的随机 DEK，被删 DEK 不恢复，既有用户密文仍以旧 DEK 加密、需按 totp.md §4.1 的恢复路径重新绑定验证器，执行删除前应先备份原行；查询路径不变（is_secret 掩码）。此外，TOTP、Passkey、Email OTP 三类认证方式配置除通用 configs API 外，另有各自的专用配置端点承载读取与更新（更新操作记录审计日志）
- 详细接口契约、验证规则和错误模型在技术设计文档中维护

**前端 / 交互边界:**

- **页面入口**：管理后台左侧导航栏 Settings 菜单项，realmId 从 UI 上下文获取
- **页面布局**：多 Tab 布局，每个配置类型对应一个 Tab（Registration、OAuth、Email 等；Turnstile 不在此页面，见 §7）
- **每个 Tab 包含**：配置标题、启用/禁用开关、配置项表单、保存/重置按钮
- **敏感字段交互**：密码/密钥类字段展示脱敏占位符，点击编辑后变为输入框
- **功能开关联动**：未配置邮件时，Registration Tab 中邮箱验证开关显示为禁用状态，并提示原因
- **开启注册的默认协议提醒**：触发 §4.1「开启注册的默认协议拦截」时，弹出可确认的提醒对话框——「前往协议设置」跳转协议配置 Tab 并放弃本次未保存的开关状态；「仍然开启」确认后继续执行保存；直接关闭对话框同样放弃本次保存
- **操作反馈**：保存成功/失败有明确反馈，测试邮件发送有结果反馈
- **welcome 邮件配置入口**：仅 admin realm 的 Settings 页显示「平台自助开通」页签，welcome 邮件卡片（发送开关 + 运营者回复邮箱输入框）与平台自助开通开关并列且相互独立；不持有 `settings.manage` 时整卡只读。回复邮箱格式错误即时提示（服务端校验为权威）；清空后保存即删除该配置项

---

## 7. 已确认决策

- OAuth 配置使用独立系统管理，不纳入 Realm Config 存储结构
- 邮件服务配置纳入 Realm Config 管理，使用 `email` 配置类型
- Settings 页面使用多 Tab 布局而非分组卡片布局
- 支付提供商配置（Creem/Stripe）在独立的 Payment Providers 页面管理，不通过 Realm Config 管理。Realm Config 中的 creem/stripe 配置类型仅用于遗留兼容，新功能应在 Payment Providers 页面操作
- 人机验证（Turnstile）配置归属 Client App 级别（每个 Client App 配置自己的 Turnstile site_key/secret_key 与启用开关），不作为 Realm 级配置管理。Realm Config 中的 `turnstile` 配置类型仅保留遗留兼容，新的人机验证配置入口在 Client App（见 [docs/prd/integration/client-app.md](/docs/prd/integration/client-app.md)）

- **DEC-realm-settings-001 · welcome 邮件的触发范围与失败隔离**（repository-fact）：仅在平台自助开通注册成功后向注册邮箱发送一封 welcome 邮件，其他建户路径不发送；发送为 best-effort 副作用，开关判定、通道判定、控制台地址解析与发送失败均只留日志，不阻塞、不回滚开通，也不向注册者暴露错误。理由：welcome 邮件是运营触达而非开通业务的一部分，邮件通道属外部依赖，不得让它决定注册结果。落点：§2.1、§4.1、§4.2、§5。重开条件：运营要求其他建户路径也发送，或要求发送失败时向注册者提示。
- **DEC-realm-settings-002 · 开关默认值双轨**（repository-fact，运营背书见 Q-realm-settings-001）：开关读取 fail-closed——配置行缺失即关闭；服务启动时幂等种子一行「开启」的开关配置（已存在则不覆盖管理员的选择），全新部署因此默认开启。理由：读侧 fail-closed 与平台自助开通开关同一姿态（配置丢失不得误发邮件）；默认开启是因为 welcome 邮件属于开箱即用的外发能力，通道未配置时发送路径自行跳过，不会误发。落点：§4.1。重开条件：运营要求默认关闭（去掉启动种子即可，读侧不变）。
- **DEC-realm-settings-003 · welcome 开关不做邮件通道前置验证**（repository-fact）：welcome 开关的写入不以 admin realm 已配置邮件服务为前提，不纳入「功能开关前置验证」。理由：前置验证面向「开启后必须靠邮件才能完成的产品流程」（注册邮箱验证）；welcome 开关默认开启，且邮件缺失不影响任何流程完成，通道未配置时发送路径自行跳过。落点：§4.1。重开条件：运营要求未配置邮件服务时禁止开启 welcome 开关。
- **DEC-realm-settings-004 · 运营者回复邮箱的写入、清空与 UI 入口**（repository-fact + user，2026-12-09）：`reply_to` 可选，写入只接受可解析的邮箱地址（非法值 400），已配置时作为 Reply-To 头与正文联系邮箱；空值不可写入，清空即删除该配置项。管理后台在 welcome 邮件卡片内提供回复邮箱输入框（Settings 平台页签），不再仅限经 API 配置。理由：写入侧校验保证已存地址一定能被发送路径解析，避免「已存却每次发送都失败」静默切断回复渠道；用户确认补 UI 入口。落点：§2.1、§4.1、§5、§6。重开条件：要求空值可直接写入以表达清空，或要求移除 UI 入口。
- **DEC-realm-settings-005 · 邮件语言与模板**（repository-fact，2026-12-24 随邮件本地化修订）：welcome 邮件按开通请求的界面语言渲染、缺省英文（语言归一化与模板查找规则见 [email-enhance.md](email-enhance.md) §4.1），经 admin realm 的邮件通道与模板存储渲染（运营者可用 `welcome` 模板覆盖），默认内容含 realm 标识、管理控制台入口与快速上手指引。理由：语言跟随开通语境，消除「界面中文、邮件英文」割裂；「固定英文」的旧边界随之收窄。落点：§4.1。重开条件：运营要求 welcome 邮件固定单一语言。

**问题记录**：

- Q-realm-settings-001（延期）：welcome 邮件「全新部署默认开启」的运营决策背书。当前实现以启动种子表达该默认（DEC-realm-settings-002），仓库内无对应的运营决策记录。

---

## 8. 参考资料

- 相关 PRD：`docs/prd/core/realm.md`
- 相关 PRD：`docs/prd/core/users.md`
- 相关 PRD：`docs/prd/integration/client-app.md`
- 相关 PRD：`docs/prd/core/realm-create.md`（welcome 邮件的触发点：平台自助开通）
- 用户故事来源见 §1 表格
