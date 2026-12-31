# Realm Settings

## 概述与范围

Realm Admin 在管理后台 Settings 页面管理本 Realm 的运行配置：注册策略、邮件服务（Resend / SMTP）、TOTP 等认证相关配置项的查看、批量更新与删除；OAuth Provider 配置由独立系统管理，不在 Realm Config 中。邮件依赖的功能开关提供前置验证；admin realm 另有平台自助开通 welcome 邮件配置（发送开关 + 运营者回复邮箱）。测试邮件发送（含速率限制）用于验证邮件配置正确性。前端 Settings 页面为多 Tab 布局。

范围外：端到端测试；配置模板功能（无预定义配置模板）；会话配置与密码策略配置（属未来扩展——密码规则由用户服务执行，不经 Realm Config 配置）；Registration 的新用户默认状态字段（`default_user_status`，未来扩展）。

前提依赖：Realm 基础设施（配置属于 Realm 级别）；权限管理系统（Realm Admin 权限检查）；OAuth Provider 独立配置系统。

## 业务规则与状态

### 通用规则

- **Realm 隔离**：所有配置项属于 Realm 级别，不同 Realm 的配置相互独立
- **权限要求**：按权限判定而非角色硬编码——查看需 `settings.view`、修改需 `settings.manage`（Realm Admin 角色默认持有，被显式授予相应权限的委托管理员亦可操作）
- **敏感信息脱敏**：密码、密钥类字段（Resend API Key、SMTP 密码等）在展示时必须脱敏（读取时密钥类配置值返回空，仅在写入时接受明文），编辑时才暴露为输入框
- **配置类型强校验**：配置写路径（单个更新、批量更新、删除）对未知配置类型一律拒绝
- **遗留兼容类型**：支付 Provider（Creem/Stripe）在独立的 Payment Providers 页面管理，Realm Config 中的对应配置类型仅用于遗留兼容，新功能应在 Payment Providers 页面操作；人机验证（Turnstile）配置归属 Client App 级（见 `docs/prd/integration/client-app.md`「业务规则与状态」），Realm Config 中的 `turnstile` 配置类型仅保留遗留兼容
- **审计要求**：关键配置变更记录审计日志
- **测试邮件速率限制**：同一 realm + 用户组合限制 3 次 / 60 秒，超限被拒绝并提示

### 邮件配置与开关前置验证

- **邮件配置完整性定义**：provider + from_address + 对应 provider 的必填字段均已填写（完整性检查不看启用标志，仅检查字段非空——即使禁用了某个邮件配置项，只要字段非空仍视为已配置）
- **功能开关前置验证**：`require_email_verification` 开关仅在邮件配置完整时可开启；未配置邮件时该开关显示为禁用状态，提示 "Email verification requires email configuration"
- **Registration 配置**：管理用户注册策略——是否开放注册（enabled）、是否需要邮箱验证（require_email_verification）、允许的邮箱域名（allowed_domains）、是否拦截一次性邮箱域名（block_disposable_domains）。`allowed_domains` 为空时不限制；非空时按标准化后的邮箱域名做不区分大小写的精确匹配，不把子域自动视为父域命中。`block_disposable_domains` 默认关闭（缺省行或非 true 值均视为关），开启后按与 `allowed_domains` 相同的精确匹配语义比对后端内置的一次性邮箱域名列表；该检查在 `allowed_domains` 之后独立执行，deny 优先——即使域名被 allowlist 显式允许，开启拦截时仍拒绝。两者均覆盖密码注册、Email OTP 自动注册及 OAuth/One Tap 等首次自动建号（各入口复用其现有域名拒绝响应，不引入新错误码），已存在账号的登录不受影响，且不经 public config 端点暴露
- **开启注册的默认协议拦截**：将 Registration 的 `enabled` 从关闭切换为开启时，若本 realm 的用户协议或隐私政策仍使用平台默认模板（未自定义），该次保存被拦截，须管理员确认后方可开启；仅拦截关闭→开启的转变，协议已自定义或注册本就处于开启状态的保存不受影响；本 Realm 的法律协议同意开关处于关闭状态（内部部署模式，见 `docs/prd/core/legal-consent-account-deletion.md`「业务规则与状态」）时该拦截不适用——关闭模式下注册入口本就不收集协议同意
- **注册开关键名统一**：注册开关使用统一配置键，Realm 创建、注册状态查询与 public config 均使用同一键名
- **OAuth 配置独立**：OAuth Provider 有独立配置系统，不在 Realm Config 中管理

### 自助开通 welcome 邮件（规则唯一定义点；触发时机见 `docs/prd/core/realm-create.md`「业务规则与状态」）

- **平台级归属**：welcome 邮件配置为 admin realm 独有，含发送开关与运营者回复邮箱两个配置项；读取与更新复用 Realm Settings 配置管理端点，按上方权限要求授权。非 admin realm 对该类型的写与删一律拒绝——signup 流程只从 admin realm 读取该配置，其他 realm 的同类型配置行只会是无效脏数据
- **开关读取 fail-closed**：开关行缺失、被停用或值不被识别为开启时一律视为关闭；与平台自助开通开关相互独立，互不读取
- **默认值**：读取缺省为关闭（开关行缺失）；部署初始化时幂等地为 admin realm 种子一行「开启」的开关配置（已存在则不覆盖管理员的选择），全新部署因此默认开启
- **触发范围**：仅在平台自助开通注册成功后，向注册邮箱发送一封 welcome 邮件；管理员建户、普通注册、第三方登录自动建号等其他建户路径不发送。配置变更只影响之后的开通，不补发、不撤回已发送邮件
- **发送不改变开通结果**：welcome 邮件是 best-effort 副作用——开关判定、邮件通道判定、控制台地址解析与发送均在开通响应之外执行，任一步失败只留日志，不阻塞、不回滚开通，也不向注册者暴露错误
- **发送前置**：admin realm 未配置可用的邮件服务时跳过发送；welcome 开关的写入不以邮件服务已配置为前提，不受上方「功能开关前置验证」约束
- **运营者回复邮箱**：可选；须为可解析的邮箱地址，服务端校验为权威，非法值写入被拒绝。已配置时作为 welcome 邮件的 Reply-To 头并渲染为邮件正文中的联系邮箱；未配置时邮件不带 Reply-To 头。空值不可写入——清空即删除该配置项
- **邮件内容与通道**：按开通请求的界面语言渲染（缺省英文，语言规则唯一定义点见 `docs/prd/core/email-enhance.md`「业务规则与状态」），经 admin realm 的邮件通道与模板存储发送（运营者可用 `welcome` 模板覆盖），默认包含 realm 标识、管理控制台入口与快速上手指引

### 关键状态与异常

- **未配置邮件 + 尝试开启邮箱验证**：开关禁用，显示提示信息，阻止开启
- **Provider 切换**：切换邮件 Provider 时，隐藏/显示对应字段（Resend 显示 API Key；SMTP 显示 Host/Port/Username/Password）
- **welcome 邮件开关关闭 / 邮件服务未配置 / 发送失败**：自助开通照常成功，注册者无任何可见差异；后两种情况仅记录日志
- **welcome 回复邮箱被清空**：删除该配置项，之后的 welcome 邮件不带 Reply-To 头；回复邮箱格式错误时保存被拒（前端即时提示，服务端校验兜底），不落任何配置项

## 功能与验收

- Realm Admin 能通过 Settings 页面成功配置 Registration、Email 各项参数；支持批量更新配置与删除单个配置项
- 邮件服务配置保存后，可通过测试邮件功能验证配置正确性；测试邮件受速率限制保护
- 未配置邮件时，邮箱验证开关处于禁用状态并有明确提示
- 敏感字段在页面展示时脱敏，仅在编辑时可见
- 不同 Realm 的配置相互隔离
- Admin Realm 管理员可在 Settings 页开启/关闭 welcome 邮件并设置或清空运营者回复邮箱，保存后持久化；不持有 `settings.manage` 的账号无法修改
- 自助开通成功后，注册者收到一封可回复至运营者联系邮箱的 welcome 邮件；开关关闭、邮件服务未配置或发送失败时，开通结果与体验不受任何影响
- Settings 页面为多 Tab 布局，每个配置类型对应一个 Tab（含配置标题、启用/禁用开关、配置项表单、保存/重置按钮）；保存成功/失败与测试邮件发送结果均有明确反馈；触发「开启注册的默认协议拦截」时弹出可确认的提醒对话框——「前往协议设置」跳转协议配置 Tab 并放弃本次未保存的开关状态，「仍然开启」确认后继续保存，直接关闭对话框同样放弃本次保存
- welcome 邮件配置入口仅 admin realm 的 Settings 页显示「平台自助开通」页签，welcome 邮件卡片（发送开关 + 运营者回复邮箱输入框）与平台自助开通开关并列且相互独立；不持有 `settings.manage` 时整卡只读；回复邮箱格式错误即时提示（服务端校验为权威），清空后保存即删除该配置项

## API 相关约束

- 接口能力范围：Realm Config 的查询、单个更新、批量更新与删除，涵盖注册、邮件、TOTP、TOTP 密钥、Passkey、白标、自定义域名、LDAP、Email OTP、平台自助开通、welcome 邮件、支付 Provider 与发票等配置类型，以及 OAuth Provider 的独立配置管理；`turnstile` 配置类型仅保留遗留兼容，不再承载有效配置
- **写路径限制（按配置类型）**：
  - `custom_domain` 与 `white_label`：通用配置接口仅放行查询，全部写路径（单个/批量更新、删除）一律拒绝——`custom_domain` 的写会绕过专用端点对域名注册映射的同步维护（见 `docs/prd/core/realm-custom-domain.md`「业务规则与状态」）；`white_label` 的写会绕过专用白标端点对品牌值的安全校验、直接把未校验值发布给第三方登录 UI，且通用删除可清除已发布品牌配置或恢复快照、绕过草稿/发布/恢复生命周期（见 `docs/prd/core/ui-custom.md`「API 相关约束」）。这两类配置行的写与删必须走各自的专用端点
  - `platform_signup` 与 `welcome_email`：仅对 admin realm 有效，非 admin realm 的写与删一律拒绝（避免产生无人读取的脏数据）
  - `totp_key`：更新（单个/批量）一律拒绝——密钥行由 TOTP 密钥服务自动供给，经 API 写入可产生不可解封或元数据畸形的行、导致该 Realm 全部 TOTP 操作失败；删除保留为运维通道但属破坏性重置：删除后服务在下次使用时重建新的加密密钥，被删密钥不恢复，既有用户密文需按 `docs/prd/auth/totp.md`「业务规则与状态」的恢复路径重新绑定验证器，执行删除前应先备份原行；查询路径不变（脱敏掩码）
  - TOTP、Passkey、Email OTP 三类认证方式配置除通用配置接口外，另有各自的专用配置端点承载读取与更新（更新操作记录审计日志）
- 详细接口契约、验证规则和错误模型在技术设计文档中维护

## 参考资料

- 用户故事：US-RA-013、US-RA-014、US-RA-015（`docs/user-stories/core/realm-admin.md`）；US-WE-002（`docs/user-stories/core/welcome-email.md`）
- 相关 PRD：`docs/prd/core/realm.md`、`docs/prd/core/users.md`、`docs/prd/core/realm-create.md`（welcome 邮件触发点：平台自助开通）、`docs/prd/core/legal-consent-account-deletion.md`（注册开启的协议拦截联动）、`docs/prd/core/email-enhance.md`（welcome 邮件语言规则）、`docs/prd/core/realm-custom-domain.md`、`docs/prd/core/ui-custom.md`、`docs/prd/integration/client-app.md`（Turnstile 归属 Client App 级）
