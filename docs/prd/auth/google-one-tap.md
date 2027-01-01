# Google One Tap 登录

## 概述与范围

第三方应用在其网站页面嵌入 Google One Tap SDK、或使用 Herald 登录页内置的 One Tap 入口，已登录 Google 的用户免页面跳转一键完成登录。Herald 服务端验证 Google ID Token 后，按与跳转式 Google 登录相同的匹配策略识别或创建用户。支持两种会话建立模式：

- 直接会话模式：One Tap 用于 Herald 自身前端登录时，Herald 直接建立会话（token family 绑定所选第一方 Client App）
- 授权码模式：One Tap 嵌入下游 OAuth Code+PKCE 流程时，Herald 签发授权码返回给第三方应用

Herald 公共配置接口（public-config）向第三方前端暴露该 Realm 全部已启用 OAuth Provider 的 client_id（有意泛化：client_id 本身非机密，secret 不暴露），其中 Google 项供前端初始化 One Tap SDK；Herald 登录页在 Realm 已启用 Google Provider（且配置了 client_id）、且当前不是第三方 OAuth 下游登录时弹出 One Tap 浮层，走直接会话模式；GIS 脚本加载失败或 Google 不展示浮层时静默降级，不影响密码/OAuth 按钮等其他登录方式。

范围外：非 Google provider 的 One Tap（Microsoft、Apple 等的无感登录）；Google Identity Services 的 FedCM 迁移（使用经典 GIS SDK）；per-Realm One Tap 专用启停配置（Realm 启用 Google Provider 即可使用 One Tap）；移动端原生 App（仅覆盖 Web 端）。

前提依赖：Realm 已配置并启用 Google OAuth Provider（复用现有 Provider 配置能力）；第三方应用域名需加入 Google OAuth Client 的授权域名列表（Authorized JavaScript origins）；现有用户匹配基础设施（open_id → email → 创建）；现有下游授权码签发机制（brokered downstream-state，见 `docs/prd/auth/oauth.md`「业务规则与状态」）。

## 业务规则与状态

- **触发位置**：One Tap 浮层可在两处弹出——第三方应用网站（由第三方自行嵌入 GIS SDK）与 Herald 自身登录页（内置入口，仅直接会话模式；登录页承载第三方 OAuth 下游登录时不弹出）
- **Provider 启用条件**：Realm 必须配置并启用 Google Provider，否则 Herald 拒绝 One Tap 凭证验证请求
- **凭证验证严格性**：Herald 必须在服务端验证 Google ID Token 的签名（使用 Google JWKS 公钥）、issuer（`accounts.google.com` / `https://accounts.google.com`）、audience（等于该 Realm 配置的 client_id）和 expiry，提取用户信息（sub、email、email_verified、name、picture）；不得信任前端传来的任何明文用户信息。Google 凭证由 Herald 后端集中验证，第三方应用不接触 Google client_secret
- **邮箱验证要求**：Google 返回的凭证中邮箱未验证（`email_verified` 为 false）时，Herald 拒绝创建用户或登录
- **用户匹配策略**：与现有跳转式 Google 登录完全一致——open_id 匹配 → 邮箱匹配 → 创建新用户；已有 Herald 账号（邮箱一致）的用户关联到已有账号，不产生重复账号
- **自动建号受 Realm 注册政策门控（注册政策优先）**：Google 凭证未命中已有用户、需要新建账号时，必须先检查当前 Realm 的注册开关。Realm 未开启自动注册时，One Tap 路径不得绕过注册政策自动建号，返回注册未开放提示（以 `409 conflict` 表达），引导用户走显式注册入口；已命中已有用户的关联登录不受此门控影响。注册政策还包括可选的注册邮箱域白名单：配置后，Google 邮箱域名不在白名单内时建号同样返回 `409 conflict`。该原则与邮箱验证码登录、其他 OAuth Provider 一致（见 `docs/prd/auth/email-otp-login.md`「业务规则与状态」、`docs/prd/auth/oauth.md`「业务规则与状态」）
- **登录同意闸门**：One Tap 属免重定向社交入口，按「社交入口视为同意」规则处理（见 `docs/prd/core/legal-consent-account-deletion.md`「业务规则与状态」「登录即同意」）：同意缺失或版本过期时，按当前生效版本记录 deemed consent 后直接签发完整会话/下游授权码，响应恒含 token 字段、不返回 `consentRequired`/`agreements`/`restrictedSession`；Google 凭据一次性、不可携带同意重放，交互式补全闸门不适用于该入口（与 Apple 原生登录、OAuth 回调直登分支同口径，见 `docs/prd/auth/oauth.md`「业务规则与状态」）
- **一次性凭证**：Google ID Token 有有效期（约 1 小时），过期后验证失败
- **共存原则**：One Tap 与跳转式 Google 登录按钮共存，互不影响；用户可通过任一方式登录
- **下游授权码模式绑定**：请求携带 `downstream_state` 时，必须指向一个已存在、未消费、与当前 realm/client_id/redirect_uri/code_challenge 完整绑定的下游授权事务（与 OAuth brokered redirect 共用校验）。对于一方 Client App 或已有授权记忆的请求直接签发授权码并返回 `redirectUri`；对于无授权记忆的非一方 Client App，遵循 RFC 6749 defer 规则——不消费 `downstream_state`、不直接发码，而是返回浏览器 token 集合与 `redirectTo`（指向 `/{realmId}/auth/consent`），由用户显式确认后再发码（见 `docs/prd/auth/oauth.md`「业务规则与状态」）
- **浮层行为**：用户关闭浮层后由 Google SDK 控制不再弹出（Cool-down），Herald 不介入；浏览器未登录 Google 时浮层不弹出，属正常降级

### 关键状态与异常

- **凭证验证失败**：签名无效、issuer 不符、audience 不匹配、已过期 → 返回认证失败，不创建任何会话或用户
- **Provider 未配置/已禁用**：返回 Provider 未配置错误
- **Google JWKS 不可达**：Herald 无法获取 Google 公钥时返回服务暂时不可用（属基础设施异常，不静默跳过验证）
- **未开启自动注册的 Realm**：未注册用户首次 One Tap 登录不创建账号，返回 `409 conflict`（注册未开放）并引导显式注册；已命中已有用户的登录不受影响

## 功能与验收

- 第三方应用网站嵌入 One Tap 后，已登录 Google 的用户能看到浮层并一键完成登录，全程无页面跳转
- Herald 后端正确验证 Google 凭证的签名、issuer、audience、expiry，拒绝篡改/伪造/过期的凭证
- 未注册用户通过 One Tap 自动创建 Herald 账号并登录成功（仅在 Realm 已开启自动注册时；未开启时返回 `409 conflict` 并引导至显式注册入口）
- 已有 Herald 账号（邮箱一致）的用户通过 One Tap 登录时关联到已有账号，不产生重复账号
- One Tap 在下游 Code+PKCE 场景中，验证通过后正确签发授权码，第三方应用可正常换取 token
- Herald 自身登录页在 Realm 启用 Google Provider 时弹出 One Tap，一键登录后直接建立会话；第三方 OAuth 下游登录场景下不弹出；GIS 不可用时静默降级、其他登录方式不受影响
- 未配置 Google Provider 的 Realm 返回明确错误
- 状态反馈：验证失败时第三方前端显示错误提示（非敏感信息）；用户关闭浮层后浮层消失，不影响其他登录方式
- 降级：浏览器未登录 Google / Google SDK 加载失败 / 域名未授权 → One Tap 不可见，页面保留常规登录入口；浮层显示条件由 Google SDK 控制（用户需已登录 Google 账号且域名已授权），Herald 不干预

## API 相关约束

- 新增一个 Google One Tap 认证端点，接收 Google ID Token 凭证，返回会话信息或下游授权码跳转地址（JSON 响应携带 `redirectUri` 字段，由第三方前端执行跳转，端点本身不发起 HTTP 重定向）；请求必须携带发起方 Herald Client App 的 `client_id`（必填非空——直登模式签发的浏览器 token family 绑定到该 Client App，与 Apple 原生登录端点的约束一致）
- 访问控制：该端点为公开端点（无需已认证身份），但必须验证 Google 凭证的有效性作为访问前提
- Realm 数据边界：Google 凭证的 audience 必须与该 Realm 配置的 client_id 一致；用户匹配和创建限定在当前 Realm 内
- 兼容性：与现有 OAuth Code+PKCE 流程兼容，下游授权事务标识机制复用现有实现；与跳转式 Google 登录共存
- 安全约束：client_secret 不出现在任何公开响应中；Google 凭证不得被记录在 tracing span 中（遵循现有 OAuth handler 的 instrumentation 治理规范）
- 第三方前端需从 Herald 公共配置接口获取 Google client_id 来初始化 GIS SDK；浮层本身由 Google SDK 渲染与定位，渲染位置由第三方控制

## 参考资料

- 用户故事：US-OT-001～003（`docs/user-stories/auth/google-one-tap.md`）；US-RU-003（`docs/user-stories/core/regular-user.md`）；US-TP-001、US-TP-015、US-TP-016（`docs/user-stories/auth/third-party-app.md`）
- 相关 PRD：`docs/prd/auth/oauth.md`（跳转式 Google 登录与 brokered 下游授权流程）、`docs/prd/core/legal-consent-account-deletion.md`（登录同意闸门）、`docs/prd/auth/email-otp-login.md`（注册政策优先）
