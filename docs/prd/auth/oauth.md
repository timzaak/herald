# OAuth 与第三方集成

## 概述与范围

Herald 提供 OAuth 2.0 授权与第三方 API 接入能力：第三方应用经 Authorization Code + PKCE 接入 Herald 登录，用户在 Herald 登录页完成认证后签发授权码回传；第三方后端用授权码换取令牌；第三方亦可用 API Key 接入第三方 API。核心能力：

- OAuth Provider 配置管理（Google、GitHub、Facebook、Apple、Discord、WeChat、WeChat Mini Program）及 Provider 启用/禁用控制
- Authorization Code + PKCE 授权码流程（OAuth 2.1 推荐模式），支持第三方 SPA 发起授权请求；state 防 CSRF、授权码一次性防重放、redirect_uri 白名单精确匹配
- 会话用户无感续接与授权同意页（consent）：已登录用户经第三方 Client 发起授权时，有授权记忆则静默发码，无授权记忆则展示同意 UI
- TOTP 二次认证流程中保持 OAuth 上下文
- 第三方 API 认证（API Key 方式）：用户登录状态验证、权限检查（batch）、用户信息获取、订阅状态查询；Ext API 另提供 Realm、User、Client App、Billing、Points 管理能力（详见各自独立 PRD）
- API Key 绑定 Client App（Client App Scope）、轮换（Rotate）、Realm 隔离与使用统计
- Herald 作为 OAuth Client 的 SSO 登录：经第三方 Provider（Google、GitHub、Facebook、Apple、Discord、微信等）跳转登录
- Herald 作为身份 Broker：把上游 IdP 认证结果转换为下游 Client App 可用的授权码
- OAuth 2.0 Device Authorization Grant（见 `docs/prd/auth/device-code.md`）；OpenID Connect 兼容身份层（叠加在授权码流程上，见 `docs/prd/auth/openid-connect.md`）

范围外：server-side token 刷新与撤销（浏览器 token 变体支持旋转 refresh token 与即时吊销，见 `docs/prd/integration/custom-user-ui.md`）；OAuth 2.0 Scope 管理（无细粒度 scope 授权页面；唯一例外是 OIDC 身份层识别字面 `openid` scope 以触发 id_token 签发，其余 scope 原样透传）；scope 级细粒度授权勾选页（同意页为 Client App 级整卡批准/拒绝）；已授权 Client 列表与主动撤销入口（当前无用户侧管理界面）；Implicit Flow（OAuth 2.1 不再包含该流程）；API Key 管理界面；Webhooks 和 GraphQL。

前提依赖：Realm 系统（OAuth Config 与 API Key 均为 Realm 级别）；权限管理系统（Realm Admin 权限检查、权限检查 API）；Client App 系统（OAuth 回调验证、redirect_uri 白名单）；用户认证系统（登录和会话管理）；临时状态存储（state、authorization_code、一次性 `consentTicket`；统一缓存后端，支持 Redis 或进程内 Moka）；TOTP 系统（二次认证）；订阅系统（订阅状态查询）；Session Token 验证（第三方 API 的会话校验）。

## 业务规则与状态

### Provider 管理

- Provider 配置为独立实体管理（不并入 Realm Config 键值配置），概念命名统一为 Provider（身份提供方）
- Provider 配置为 Realm 级别资源，仅 Realm Admin 可管理；每个 Realm 可配置多个 Provider，可独立启用/禁用，禁用的 Provider 不在登录页显示、不参与授权流程
- Provider 配置包含 Client ID、Client Secret、Scopes 和启用状态；各 Provider Type 有默认 Scopes 配置；WeChat Provider Scope 仅允许 `snsapi_login`，WeChat Mini Program 不使用 Scope
- 编辑 Provider 时 Client Secret 为可选（留空表示保持原值）；前端不显示已存储的 Client Secret
- 删除 Provider 需要二次确认

### 授权码流程

- 第三方 SPA 必须使用 Authorization Code + PKCE 流程，不支持 Implicit Flow
- Client App 必须存在且已启用；redirect_uri 必须在白名单中精确匹配（origin + port 完全一致）。例外：第一方 Client App（内置管理控制台/用户账户中心）回调固定为 Herald 自有前端路由；CIMD 自证客户端无 client_app 数据行，回调地址取自其客户端元数据文档（资格与安全约束见 `docs/prd/integration/mcp-server-auth.md`「业务规则与状态」）
- redirect_uri 仅允许 http/https 协议，拒绝协议相对 URL 与 `javascript:` 等危险协议；http 与 https 在所有环境（含生产）均放行——应用层不按环境强制 HTTPS，这是有意的产品决策：该流的安全边界是白名单精确匹配 + 授权码绑定 client_id/redirect_uri/PKCE（scheme 强制不在其上增加实质约束），端到端传输安全由部署层 TLS 终结/反向代理保障；出现因生产 http 回调导致的安全事件，或产品决定恢复应用层强制时，重开此规则
- 访问令牌必须通过 HTTPS 传输
- 授权码在签发时绑定 client_id、redirect_uri 与 code_challenge，令牌交换时逐一校验；PKCE 的 code_challenge 必须使用 S256 方法（SHA256）
- State、authorization_code 与一次性 `consentTicket` 必须一次性使用，验证/兑换后立即失效
- 无 OAuth 参数时，登录行为与普通登录完全一致；OAuth 参数不完整（oauthClientId、redirectUri、state 缺少任意一项）时明确报错，不静默降级为普通登录
- 授权请求接受可选 `scope` 与 `nonce` 参数（存入授权事务状态，随授权码记录传递）；唯一的 scope 语义是识别**字面且区分大小写**的 `openid` token——命中时令牌交换在 access_token 之外额外签发 RS256 `id_token`（回显 `nonce`），未命中时响应完全不含 `id_token` 字段；其余 scope 不做任何解释，原样透传。OIDC 专属语义见 `docs/prd/auth/openid-connect.md`「业务规则与状态」
- Google One Tap 与 Apple 原生直连登录由专属 PRD 承载（`docs/prd/auth/google-one-tap.md`、`docs/prd/auth/support-mobile-apple-login.md`），不经本流程的授权码交换
- **授权同意页三分支**：授权请求固定重定向到 SPA 授权同意页（`/{realmId}/auth/consent`，参数原样携带），分支由同意页与后端登录入口共同强制（RFC 6749）——未登录用户（含仅持有其他 Realm 会话的访客：该会话在本 Realm 不可用，视同未登录转登录页；refresh token 按 Realm 分槽持久化，登录本 Realm 不挤掉原 Realm 会话）带全参转登录页；登录完成后，**全部登录入口**（密码、LDAP、SMS OTP、TOTP/Passkey、企业 pending/组织 LDAP/SAML、Google One Tap、Apple 原生、社交 OAuth 回调及微信）口径一致：对于一方 Client App 或已有覆盖授权记忆（`user_client_grant` / `external_resource_grant`）的请求直接发码；对于无授权记忆的第三方/CIMD/外部资源请求，登录入口**不消费 `oauth:state`、不直接签发授权码**，而是建立正常浏览器会话并回跳 `/{realmId}/auth/consent` 由用户显式确认后再发码（JSON 入口返回 token 集合 + `redirectTo`；HTTP 302 回调入口如社交 OAuth、微信、SAML 写入短时一次性 `consentTicket` 并 302 至同意页，同意页经公开端点 `POST /api/oauth/{realmId}/consent/ticket` 原子兑换 token 集合并立即从 URL 移除票据；票据基于统一 `CacheBackend` 实现，同时兼容 Redis 与进程内 Moka）；跳转登录页所携 `clientId` 为该 Realm 解析出的登录续接第一方 Client——优先内置 `admin-web-console`，兜底任一启用的第一方 Client，Realm 无任何启用第一方 Client 时该次授权直接失败（不播种 state）；已登录且对该 Client 已有授权记忆（由令牌兑换成功统一写入，覆盖密码/TOTP/Passkey/LDAP/社交/同意页全部发码入口）时静默批准并跳回 redirect_uri 携带授权码；已登录且无授权记忆时展示应用名/图标的同意 UI，批准发码、拒绝按 RFC 6749 以 `error=access_denied` 回跳。一方 Client App 视为登录即授权，不展示同意 UI
- 未认证 OAuth 端点实施 per-IP 速率限制，超限返回 429：授权与令牌端点一档；发起 Provider 登录（含上游 JWKS/code2session 拉取）与设备授权流的授权入口更低一档（阈值均为后端统一常量管理的运行默认值，非对外契约，第三方集成方须处理 429）

### 第三方 API 接入（API Key）

- 第三方应用使用 API Key 认证，与 session token 认证体系分离：API Key 认证用于第三方 API、不用于内部 API；Session Token 认证用于内部 API、不用于第三方 API；API Key 必须通过 HTTPS 传输
- 第三方应用不能访问 Herald 管理后台
- API Key 绑定到特定 Realm，只能访问所属 Realm 的资源；可绑定到特定 Client App（Client App Scope），绑定后只能访问该 Client App 所属资源；Admin API Client（`admin-api-client`）的 API Key 不受 Client App Scope 限制，可跨 App 访问；未绑定 Client App 的 API Key 同样不受限制
- API Key 轮换：生成新密钥并立即失效旧密钥，返回新明文密钥（仅展示一次）；轮换主动驱逐旧密钥的认证缓存条目（更新前后各一次以防竞态回填），驱逐失败时旧密钥最长残留至缓存过期——认证侧在缓存不可用时本就失败关闭，缓存过期仅作兜底（与 `docs/prd/integration/api-key-roles.md`「业务规则与状态」同口径）
- API Key 有启用/禁用和过期时间控制；无效、缺失、过期或禁用的 API Key 一律返回 401
- 记录 API Key 最后使用时间（节流更新）；验证失败时不更新使用统计
- 无效 session token 在权限检查时返回 `allowed: false`，而非报错

### Herald 作为 OAuth Client 的 SSO 登录

- Herald 经第三方 Provider 登录入口发起授权，回调路径接收 Provider 授权结果，创建或关联 OAuth 用户账户，完成 SSO 登录
- 通用跳转式链路实际服务 Google、GitHub、Facebook、Apple、Discord；微信网站登录由专属路由承载，不经通用登录入口；`wechat_miniprogram` 不经通用登录入口：Provider 未配置或已禁用凭据时返回 404，已配置时因不生成授权 URL 返回 400，登录走专用 code2session 端点
- OAuth 账户通过 open_id 关联用户；未命中 provider 身份时才按 Email 匹配。回调是由一次性 state 约束的未认证入口，不以浏览器中是否另有 Herald 会话作为关联依据；Email 命中既有账号时 Provider 返回的邮箱必须已验证，未验证邮箱不得用于关联既有账号（防止经 Provider 未验证邮箱接管既有密码账号，如 GitHub 非主邮箱）。唯一例外是由已验签 provider subject 确定性生成且完全匹配的内部占位邮箱：它既是未返回邮箱的社交登录（Facebook/Apple/WeChat）常态化建号的账户邮箱形态，也用于恢复「账号已创建但 provider link 未落账」的失败重试
- Facebook 同样适用上述邮箱验证要求（fail-closed）：Facebook 不向第三方应用暴露可靠的邮箱级验证标志（Graph 的 `verified` 字段是已废弃的账号级徽章，非邮箱验证信号），因此 Graph 返回邮箱时 `email_verified` 一律置为 `false`，不得仅凭未验证邮箱自动关联既有账号（命中既有账号时 fail-closed 拒绝）；建号一律不使用未验证真实邮箱——无论 Graph 是否返回邮箱，均按 Apple/WeChat 同款占位策略铸造 `{id}@facebook.placeholder` 占位邮箱（未验证）建号并继续登录，不进入 Email 关联路径，后续登录靠 Facebook 用户唯一标识命中（首封信箱补全规则见 `docs/prd/core/users.md`「业务规则与状态」「邮箱管理」）
- **自动建号受 Realm 注册政策门控（注册政策优先）**：Provider 凭证未命中已有用户、需要新建账号时，必须先检查当前 Realm 的注册开关。Realm 未开启自动注册时，OAuth 路径不得绕过注册政策自动建号，返回注册未开放提示（以 `409 conflict` 表达），引导用户走显式注册入口；已命中已有用户的关联登录不受此门控影响。注册政策还包括可选的注册邮箱域白名单（见 `docs/prd/core/realm-settings.md`）：配置后，Provider 邮箱域名不在白名单内时建号同样返回 `409 conflict`；白名单为空表示不限。该原则与邮箱验证码登录一致（见 `docs/prd/auth/email-otp-login.md`「业务规则与状态」），对所有 OAuth Provider 统一适用

### Herald 作为身份 Broker（brokered downstream-state redirect）

- 第三方 Client App 已在授权端点发起自身的 Authorization Code + PKCE 授权事务时，可在跳转 Provider 登录时携带 `downstream_state` 参数，将该事务标识传递给 Herald
- `downstream_state` 必须指向一个已存在、未消费、与当前 realm/client_id/redirect_uri/code_challenge 完整绑定的下游授权事务；校验失败拒绝发起 Provider 授权
- Provider 回调时若上下文携带有效的 `downstream_state`，Herald 不为该用户创建 Herald 自身会话，而是消费该下游 state（一次性）并签发一个一次性 `authorization_code`，重定向回下游 Client App 的 `redirect_uri`（携带 `code` 与 `state`）
- 下游授权分支执行登录同意的「社交入口视为同意」规则（见 `docs/prd/core/legal-consent-account-deletion.md`「业务规则与状态」）：签发前先评估同意状态，同意缺失或版本过期时按当前生效版本记录 deemed consent（best-effort，写入失败仅告警不阻断）后正常消费 `downstream_state` 并签发授权码；provider 一次性凭据无法携带同意重放登录，交互式补全闸门仅保留在凭据入口与设备授权码流。重定向式入口的协议展示由登录页在跳转前完成
- 下游 Client App 随后经既有令牌端点 + PKCE 校验换取令牌，与普通 Authorization Code + PKCE 流程一致
- 该流程使 Herald 在充当 OAuth Client（对接 Google 等 IdP）的同时充当下游 Client App 的身份 Broker，把 IdP 认证结果转换为下游可用的授权码

### 第一方直登分支（无 downstream_state）

- Provider 回调 / Google One Tap / Apple 原生登录 / WeChat 直登在无下游上下文时为第一方直登：校验通过后为用户签发第一方浏览器 token family（完整会话）
- 直登分支执行登录同意的「社交入口视为同意」规则：同意缺失或版本过期时按当前生效版本记录 deemed consent 后直接签发完整 token family，响应始终携带 token 字段、不再返回 `consentRequired`/`agreements`/`restrictedSession`；重定向式入口的协议展示由登录页在跳转前完成（第一方前端承担展示义务）
- **闸门降级口径**：下游授权、第一方直登、设备授权码流各分支的同意状态/生效协议查询发生存储故障时，闸门按 legal-consent PRD 的既定取舍 fail-open 放行并记录告警（可用性优先），不视为同意已记录

### TOTP + OAuth 兼容

- TOTP 临时会话中保存 OAuth 上下文（oauth_client_id、redirect_uri、state）
- TOTP 验证成功后检查临时会话中的 OAuth 字段，有 OAuth 字段时走同样的授权码生成逻辑

### 关键状态与异常

- **Provider 状态**：Enabled / Disabled——禁用的 Provider 不在登录页展示、不参与授权流程
- **Client App 状态**：Enabled / Disabled——禁用的 Client App 拒绝所有 OAuth 授权请求；该检查实时生效，禁用同时使其名下 API Key 的鉴权立即失效（包括缓存命中路径，返回 401）
- **API Key 状态**：Enabled / Disabled / Expired——无效状态均返回 401
- **authorization_code**：一次性，使用后立即失效
- **state token**：一次性，校验后立即失效，有效期 5 分钟。授权请求播种 state 采用先到先得：同值 state 已存在未消费的 pending 事务时拒绝该次授权请求（400），防止已知受害者 state 值的攻击者在登录完成前用自身 client_id/redirect_uri/PKCE 重播种（state fixation）；客户端应为每次流程生成新的随机 state
- **授权记忆**：每用户每 Client App 至多一条；令牌兑换成功时写入（仅非一方 Client），写入失败仅告警（降级为下次多确认一次，绝不跳过确认）；同一 state 的同意决定（批准或拒绝）一次性消费 state，拒绝不写授权记忆；同意批准被法律条款闸门拦截时不消费 state，用户补记同意后重交即可
- **异常处理**（下列「提示」为用户可见语义，即前端落地页呈现的友好文案口径，不是后端错误消息的逐字契约；后端实际返回英文错误消息/错误码，端点级错误模型以技术设计为准）：
  - 用户拒绝授权（provider 按 RFC 6749 回调携带 error/error_description、无 code）：下游授权分支消费 pending 的 `downstream_state` 后重定向回下游 `redirect_uri`（携带 `error` 与 `state`，由下游自行呈现）；第一方直登分支返回统一拒绝体（错误码 + 友好信息，与成功响应同形以便落地页统一渲染），不签发任何会话或 token
  - State Token 验证失败（不存在或已过期）：提示「登录链接已过期，请重新发起登录」
  - 授权码无效或过期：提示「授权失败，请重新登录」
  - 获取用户信息失败：提示「无法获取用户信息，请联系管理员」
  - Email 冲突：Provider 邮箱已验证时自动关联到已有用户；未验证时拒绝以该邮箱关联既有账号。OAuth 回调不依赖或信任当前浏览器会话，关联授权来自已校验的 provider 凭证与一次性 state
  - Provider 被禁用/删除：在列表 API 中过滤掉禁用的 Provider

## 功能与验收

- OAuth Provider 可在管理后台完成完整的增删改查，Provider 启用/禁用即时生效
- 第三方 SPA 可成功发起 Authorization Code + PKCE 授权流程，完成用户认证和令牌交换
- 所有一次性凭证（state、authorization_code）使用后不可重用
- redirect_uri 非白名单地址被拒绝，前缀匹配被拒绝
- TOTP 二次认证场景下 OAuth 流程可正常完成
- 第三方应用可通过 API Key 完成用户登录验证、权限检查和订阅查询；API Key 实现严格的 Realm 隔离，不可跨租户访问
- 无效/过期/禁用的凭证均返回正确的错误状态
- OAuth 参数不完整时前端明确报错，不静默降级
- 已有一方会话的用户经任一第三方 Client 发起授权可完整走通：无授权记忆时出现同意页、批准后拿到授权码；有授权记忆时无感跳回 redirect_uri；拒绝以 access_denied 回跳且 state 一次性消费
- 持有其他 Realm 会话的用户（如管理控制台会话）经第三方 Client 发起授权同样可完整走通：被转至本 Realm 登录页完成认证发码，且原 Realm 会话不受影响；Realm 内置管理控制台 Client 被禁用时，授权流程改经其余启用的第一方 Client 续接登录，不受影响
- 管理端呈现：Provider 配置入口在 Settings 页面的 Providers Tab，列表展示名称、Client ID、状态（不同颜色 Badge 区分）、Scopes 和操作按钮（编辑、启用/禁用切换、删除）；新增/编辑经对话框表单（Provider Type 下拉、Client ID、Client Secret 编辑时可选并提示留空保持不变、Scopes 多选、Enabled 开关）；删除需二次确认
- 登录页动态加载已启用的 Provider 列表，展示为独立的登录按钮；search schema 支持 OAuth 上下文参数（oauthClientId、redirectUri、state），参数完整时提交登录一并传给后端，不完整时显示错误提示；后端返回 redirectTo 时直接跳转第三方回调（安全性由后端白名单保证）；TOTP 完成后同样支持 redirectTo 跳转
- 登录页与管理台的纯呈现层变更（Provider 品牌图标、控件布局与视觉优先级，如密码表单优先的重设计）不属本 PRD 契约：上述行为规则（列表加载、参数透传、跳转语义）不因呈现层调整而改变
- 涉及第三方接入时，明确区分 Herald 后台完成的流程和第三方应用/外部平台完成的流程

## API 相关约束

- OAuth Provider 管理接口为 Realm 级别资源，仅 Realm Admin 可访问
- 第三方 OAuth 授权涉及授权（Client App 校验和同意页重定向）、同意（会话用户授权探测/决定，Bearer 认证，含每用户限流）与令牌（授权码校验、令牌签发和授权记忆写入）三个核心能力；权限检查接口支持 batch 模式（多个 rules）；订阅查询接口在无订阅时返回 free tier 信息
- API Key 轮换需要 `api_keys.manage` 权限；轮换端点路径无 Realm 段，Realm 由 admin 会话钉定
- OpenID Connect 兼容端点叠加在本 PRD 核心端点上（discovery、JWKS、userinfo；流程携带 `openid` scope 时令牌响应返回 `id_token`，并接受 RFC 6749 form-urlencoded 请求体），端点契约与错误语义见 `docs/prd/auth/openid-connect.md`
- Device Authorization Grant 完整实现（RFC 8628），端点包含授权、令牌、验证、确认，见 `docs/prd/auth/device-code.md`
- 详细端点契约、认证方式和错误模型下沉到技术设计或接口说明文档

## 参考资料

- 用户故事：US-TP-001～004、US-TP-006、US-TP-007、US-TP-015、US-TP-016（`docs/user-stories/auth/third-party-app.md`）；US-TP-008、US-TP-010（`docs/user-stories/auth/client-app-settings.md`）；US-BI-007（`docs/user-stories/billing/subscription.md`）；US-RU-008、US-RU-010（`docs/user-stories/core/regular-user.md`）
- 相关 PRD：`docs/prd/core/realm-settings.md`、`docs/prd/core/users.md`（邮箱管理与占位邮箱）、`docs/prd/core/legal-consent-account-deletion.md`（登录同意闸门）、`docs/prd/integration/client-app.md`、`docs/prd/integration/custom-user-ui.md`、`docs/prd/integration/mcp-server-auth.md`（CIMD 自证客户端）、`docs/prd/integration/api-key-roles.md`（API Key 认证缓存口径）、`docs/prd/auth/permissions.md`、`docs/prd/auth/totp.md`、`docs/prd/auth/device-code.md`、`docs/prd/auth/openid-connect.md`、`docs/prd/auth/google-one-tap.md`、`docs/prd/auth/support-mobile-apple-login.md`、`docs/prd/auth/support-discord.md`
