# 苹果手机 App native 登录

## 概述与范围

接入方（第一方或第三方）的 iOS App 在 App 内调用苹果系统原生授权（Sign in with Apple native SDK），用户在系统弹窗中确认后，App 拿到 Apple 签发的身份凭证（identityToken）提交给 Herald 后端校验；Herald 在服务端校验签名（RS256）、签发者、受众和有效期，提取 Apple 用户唯一标识（sub）与邮箱信息（email、email_verified），按与现有 Apple web 跳转登录一致的匹配策略识别或创建用户——保证同一 Apple 用户在 web 与 native 两条路径关联到同一账号。Herald 侧为纯后端能力：Herald 无自建 iOS App 计划，Web 前端（管理控制台/登录页）无任何改动，iOS 端由接入方自行实现。支持两种会话建立模式（完全对齐 Google One Tap）：

- 直接会话模式：iOS App 对应 Herald 中的第一方 Client App 时，Herald 直接签发该 App 的会话
- 下游授权码模式：iOS App 通过 Authorization Code + PKCE 接入（第三方 Client App）时，Herald 签发一次性授权码，接入方再凭 PKCE 换取令牌

范围外：Herald 自有 iOS App（本能力为纯后端能力，iOS 端不在本仓库范围）；Herald Web SPA 改动（Apple Provider 的现有配置表单字段对 native 路径已足够）；Apple web 跳转登录的 client_secret 自动签发缺陷修复（该问题独立，native 路径不调 Apple token 端点、不使用 client_secret，天然绕开）；通过 authorizationCode 换 Apple 上游 refresh_token（不代理调用 Apple 上游接口，不存 Apple 访问令牌或刷新令牌，只校验 identityToken 完成身份落账）；Apple web redirect 登录本身（既有能力，native 与之并存且关联同一 Apple 用户）；macOS / iPadOS / Android 的 Apple 登录（仅覆盖 iOS App native 场景）。

前提依赖：Realm 已配置并启用 Apple OAuth Provider（复用现有 Apple Provider 配置：Client ID、启用状态；native 路径只读取 Client ID 用于受众校验和启用状态，不新增 native 专用配置项）；接入方的 iOS App 需在 Apple Developer 后台启用 Sign in with Apple capability，并配置与 Herald Realm Apple Client ID（Service ID）一致的受众；现有用户匹配基础设施（open_id → email → 创建）；现有下游授权码签发机制（brokered downstream-state，见 `docs/prd/auth/oauth.md`「业务规则与状态」）；现有直接会话签发能力（浏览器 token family）。

## 业务规则与状态

- **触发位置**：Apple 原生授权在**接入方的 iOS App 内**由苹果系统弹窗触发，不在 Herald Web 登录页触发；Herald 仅作为后端凭证校验与会话签发方
- **Provider 启用条件**：Realm 必须配置并启用 Apple Provider，否则 Herald 拒绝校验 native 凭证
- **凭证校验严格性**：Herald 必须在服务端校验 Apple identityToken 的签名（使用 Apple JWKS 公钥）、签发者（`https://appleid.apple.com`）、受众（等于该 Realm 配置的 Apple Client ID）和有效期，不得信任 App 传来的任何明文用户信息
- **用户匹配策略**：与现有 Apple web 跳转登录完全一致——Apple 用户唯一标识（sub）匹配 → 邮箱匹配 → 创建新用户；Apple 不提供 union_id（与微信不同）
- **自动建号受 Realm 注册政策门控（注册政策优先）**：Apple identityToken 未命中已有用户、需要新建账号时，必须先检查当前 Realm 的注册开关。Realm 未开启自动注册时，native 路径不得绕过注册政策自动建号，返回注册未开放提示（以 `409 conflict` 表达），引导用户走显式注册入口；已命中已有用户的关联登录不受此门控影响。注册政策还包括可选的注册邮箱域白名单：配置后，Apple 邮箱域名不在白名单内时建号同样返回 `409 conflict`；无邮箱时生成的 `@apple.placeholder` 占位邮箱同样接受白名单检查——配置白名单的 Realm 需将 `apple.placeholder` 纳入白名单，否则该路径无法建号（与「首次建号邮箱缺失仍能建号」仅在白名单为空/含占位域时兼容）。该原则与邮箱验证码登录、其他 OAuth Provider 一致（见 `docs/prd/auth/email-otp-login.md`「业务规则与状态」、`docs/prd/auth/oauth.md`「业务规则与状态」）
- **邮箱处理规则**（与 Apple web 跳转登录行为一致）：
  - 凭证返回邮箱时要求 `email_verified == true` 才可用于账号关联或建号：未验证邮箱既不得关联既有账号、也不得用于自动建号，登录被拒绝——与 `docs/prd/auth/oauth.md`「业务规则与状态」对 Provider 未验证邮箱的通用规则一致（实践中 Apple 对已返回邮箱恒报 verified，该分支为防御性守卫）
  - Apple 中转邮箱（`@privaterelay.appleid.apple.com`）是合法可收信地址，作真实邮箱处理，不生成占位邮箱
  - 凭证未返回邮箱 + Apple 用户唯一标识未命中已有 provider 记录（首次建号）→ 生成 `{sub}@apple.placeholder` 占位邮箱并标记未验证后建号（对齐微信占位邮箱策略，见 `docs/prd/auth/wechat-oauth.md`「业务规则与状态」；首封信箱补全由第一方前端的占位邮箱闸门引导，见 `docs/prd/core/users.md`「业务规则与状态」「邮箱管理」）
  - 凭证未返回邮箱 + Apple 用户唯一标识命中已有 provider 记录（存量用户后续登录）→ 不依赖邮箱，直接靠唯一标识匹配
- **不调 Apple token 端点**：native 路径只校验 identityToken，不使用 authorizationCode 换 Apple 上游令牌，不使用 client_secret
- **不存上游令牌**：遵循「社交登录只做身份落账」设计原则，不存 Apple access_token / refresh_token / id_token
- **一次性凭证**：Apple identityToken 是有有效期的 JWT，过期后校验失败
- **共存原则**：native 登录与 Apple web 跳转登录按钮共存，互不影响；与现有其他 Provider（Google、GitHub、Facebook、WeChat 等）共存
- **下游授权码模式绑定**：请求携带下游授权事务标识时，必须指向一个已存在、未消费、与当前 realm / client_id / redirect_uri / code_challenge 完整绑定的下游授权事务（与 OAuth brokered redirect 共用校验）。对于一方 Client App 或已有授权记忆的请求直接签发授权码并返回 `redirectUri`；对于无授权记忆的非一方 Client App，遵循 RFC 6749 defer 规则——不消费 `downstream_state`、不直接发码，而是返回浏览器 token 集合与 `redirectTo`（指向 `/{realmId}/auth/consent`），由用户显式确认后再发码（见 `docs/prd/auth/oauth.md`「业务规则与状态」）
- **登录同意闸门**：native 登录属免重定向社交入口，按「社交入口视为同意」规则处理（见 `docs/prd/core/legal-consent-account-deletion.md`「业务规则与状态」「登录即同意」）：同意缺失或版本过期时，按当前生效版本记录 deemed consent 后直接签发完整会话或下游授权码——直登分支响应恒含 token 字段、不返回 `consentRequired`/`agreements`/`restrictedSession`，下游分支正常消费下游事务标识签发授权码；Apple 凭据一次性、无法携带同意重放，交互式补全闸门不适用于该入口。与 Google One Tap、OAuth 回调直登分支同口径（见 `docs/prd/auth/oauth.md`「业务规则与状态」）。同意记录为 best-effort，写入失败仅记录告警、不阻断登录

### 关键状态与异常

- **凭证校验失败**：签名无效、签发者不符、受众不匹配、已过期 → 返回认证失败，不创建任何会话或用户
- **Provider 未配置/已禁用**：返回 Apple Provider 未配置错误
- **Apple JWKS 不可达**：Herald 无法获取 Apple 公钥时返回服务暂时不可用（属基础设施异常，不得静默跳过校验）
- **用户取消 Apple 授权**：用户在 iOS 系统弹窗中取消或不允许授权 → App 不向 Herald 提交凭证，Herald 不介入
- **未在 Apple Developer 启用 capability**：系统弹窗无法拉起，属接入方配置问题，不在 Herald 范围
- **Realm 未开启自动注册**：未注册用户首次通过 native 登录不创建账号，返回 `409 conflict`（注册未开放），引导用户走显式注册入口；已命中已有用户的登录不受影响

## 功能与验收

- iOS App 内用户通过苹果系统弹窗完成 Apple 授权后，提交 identityToken 给 Herald，Herald 校验通过并签发该 App 的会话或下游授权码，全程不离开 App
- Herald 后端正确校验 Apple identityToken 的签名、签发者、受众、有效期，拒绝篡改/伪造/过期的凭证
- 未注册用户通过 native 登录自动创建 Herald 账号并登录成功（仅在 Realm 已开启自动注册时；未开启时返回 `409 conflict` 并引导至显式注册入口）；首次建号且邮箱缺失时仍能建号（占位邮箱、未验证），不被拒绝
- 已有 Herald 账号的用户（之前通过 Apple web 跳转或其他方式注册）通过 native 登录时关联到已有账号，不产生重复账号
- native 登录在下游 Code+PKCE 场景中，校验通过后正确签发一次性授权码，接入方可凭 PKCE 换取令牌
- 未配置 Apple Provider 的 Realm 返回明确错误；Apple JWKS 不可达时返回服务暂时不可用，不静默跳过校验

## API 相关约束

- 新增一个 Apple native 认证端点，接收 Apple identityToken 凭证，返回会话信息或下游授权码跳转地址（JSON 响应携带 `redirectUri` 字段，由 App 自行执行跳转，端点本身不发起 HTTP 重定向）
- 访问控制：该端点为公开端点（无需已认证身份），但必须校验 Apple identityToken 的有效性作为访问前提；下游授权码分支必须校验下游授权事务标识的合法性
- Realm 数据边界：Apple identityToken 的受众必须与该 Realm 配置的 Apple Client ID 一致；用户匹配和创建限定在当前 Realm 内
- 兼容性：与现有 OAuth Code+PKCE 流程兼容，下游授权事务标识机制复用现有实现；与 Apple web 跳转登录、Google One Tap、其他 Provider 共存；不依赖、不修改 Apple web redirect 的 client_secret 路径
- 安全约束：client_secret 不出现在任何公开响应中（native 路径本身不使用 client_secret）；Apple identityToken 不得被记录在 tracing span 中（遵循现有 OAuth handler 的 instrumentation 治理规范）；会话建立后遵循现有 session 安全策略（如客户端绑定）
- Herald Web SPA（管理控制台 / 登录页）无任何改动；iOS App 内的 Apple 原生授权弹窗由苹果系统渲染、接入方 iOS 代码触发，不在 Herald 控制范围

## 参考资料

- 用户故事：US-AL-001～003（`docs/user-stories/auth/support-mobile-apple-login.md`）；US-RU-003（`docs/user-stories/core/regular-user.md`）；US-TP-001、US-TP-015、US-TP-016（`docs/user-stories/auth/third-party-app.md`）；US-OE-001（`docs/user-stories/auth/oauth-extension.md`）
- 相关 PRD：`docs/prd/auth/google-one-tap.md`（架构参照）、`docs/prd/auth/wechat-oauth.md`（占位邮箱范式参照）、`docs/prd/auth/oauth.md`（Apple web redirect SSO 与 brokered downstream-state redirect 基线）、`docs/prd/core/users.md`（首封信箱补全）
- 角色定义：`docs/user-stories/_roles.md`
