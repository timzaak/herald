# Google One Tap 登录 产品需求文档 (PRD)

**创建时间**: 2026-07-19
**优先级**: P1
**所属域**: auth

---

## 1. 相关用户故事

> 详细故事与验收标准请查看 `docs/user-stories/` 中对应文档。

| US-ID | 标题 | 优先级 | 来源 |
|-------|------|--------|------|
| US-OT-001 | 通过 One Tap 在第三方应用一键登录 | P0 | `docs/user-stories/auth/google-one-tap.md` |
| US-OT-002 | 第三方应用集成 One Tap | P0 | `docs/user-stories/auth/google-one-tap.md` |
| US-OT-003 | One Tap 用户与已有账号关联 | P1 | `docs/user-stories/auth/google-one-tap.md` |
| US-RU-003 | OAuth 第三方登录 | P1 | `docs/user-stories/core/regular-user.md` |
| US-TP-001 | OAuth 授权码登录 | P0 | `docs/user-stories/auth/third-party-app.md` |
| US-TP-015 | 第三方 Web SPA 发起 SSO 登录 | P1 | `docs/user-stories/auth/third-party-app.md` |

---

## 2. 范围界定

### 2.1 包含功能

- **第三方应用页面嵌入 One Tap**：第三方应用在自身网站页面上嵌入 Google One Tap SDK，弹出 Google 账号浮层
- **Herald 后端验证 Google 凭证**：Herald 接收第三方前端传来的 Google ID Token（JWT），验证签名、签发者（issuer，`accounts.google.com` / `https://accounts.google.com`）、受众（audience）和有效期，提取用户信息（sub、email、email_verified、name、picture）
- **用户身份匹配与创建**：验证通过后，使用与现有跳转式 Google 登录相同的匹配策略（open_id → email → 创建）识别或创建 Herald 用户
- **两种会话建立模式**：
  - 直接会话模式：One Tap 用于 Herald 自身前端登录时，Herald 直接建立 session
  - 授权码模式：One Tap 嵌入下游 OAuth Code+PKCE 流程时，Herald 签发授权码返回给第三方应用
- **公开配置暴露 client_id**：Herald 公共配置接口（public-config）向第三方前端暴露该 Realm 全部已启用 OAuth Provider 的 client_id（有意泛化，client_id 本身非机密，secret 不暴露），其中 Google 项供前端初始化 One Tap SDK
- **Herald 自身登录页嵌入 One Tap**：Herald 登录页在 Realm 已启用 Google Provider（且配置了 client_id）、且当前不是第三方 OAuth 下游登录时弹出 One Tap 浮层，走直接会话模式（token family 绑定所选第一方 Client App）；GIS 脚本加载失败或 Google 不展示浮层时静默降级，不影响密码 / OAuth 按钮等其他登录方式

### 2.2 不包含功能 (Out of Scope)

- **非 Google provider 的 One Tap**：不覆盖 Microsoft、Apple 等 provider 的类似无感登录
- **Google Identity Services 的 FedCM 迁移**：使用经典 GIS SDK，不做 FedCM 适配
- **管理员配置 One Tap 开关**：本轮不新增 per-realm 的 One Tap 启停配置，只要 Realm 启用了 Google Provider 即可使用 One Tap
- **移动端原生 App 的 One Tap**：仅覆盖 Web 端

### 2.3 依赖项

- **Google Provider 配置**：Realm 必须已配置并启用 Google OAuth Provider（复用现有 Google Provider 配置能力）
- **Google Cloud Console 配置**：第三方应用域名需加入 Google OAuth Client 的授权域名列表（Authorized JavaScript origins）
- **现有用户匹配基础设施**：复用现有用户匹配能力（open_id → email → 创建）
- **现有下游授权码签发机制**：复用现有下游授权交易标识 + 授权码签发流程（见 [OAuth](oauth.md) §4.1 brokered downstream-state redirect，US-TP-001/015/016）

---

## 4. 业务规则与状态

### 4.1 业务规则

- **触发位置**：One Tap 浮层可在两处弹出——**第三方应用网站**（由第三方自行嵌入 GIS SDK）与 **Herald 自身登录页**（内置入口，仅直接会话模式；当登录页承载第三方 OAuth 下游登录时不弹出）
- **Provider 启用条件**：Realm 必须配置并启用 Google Provider，否则 Herald 拒绝 One Tap 凭证验证请求
- **凭证验证严格性**：Herald 必须在服务端验证 Google ID Token 的签名（使用 Google JWKS 公钥）、issuer、audience（等于该 Realm 配置的 client_id）和 expiry，不得信任前端传来的任何明文用户信息；Google 凭证由 Herald 后端集中验证，第三方应用不接触 Google client_secret
- **邮箱验证要求**：Google 返回的凭证中邮箱未验证时，Herald 拒绝创建用户或登录
- **用户匹配策略**：与现有跳转式 Google 登录完全一致——通过 Google 用户 ID（open_id）匹配 → 邮箱匹配 → 创建新用户
- **自动建号受 Realm 注册政策门控（注册政策优先）**：当 Google 凭证未命中已有用户、需要新建账号时，必须先检查当前 Realm 的注册开关（`registration.enabled` / `is_registration_enabled`）。Realm 未开启自动注册时，One Tap 路径**不得**绕过注册政策自动建号，返回注册未开放提示（实现上以 `409 conflict` 表达），引导用户走显式注册入口。已命中已有用户的关联登录不受此门控影响。注册政策还包括可选的注册邮箱域白名单（`registration.allowed_domains`）：配置后，Google 邮箱域名不在白名单内时建号同样返回 `409 conflict`。该原则与邮箱验证码登录、其他 OAuth Provider 一致（见 `docs/prd/auth/email-otp-login.md` §4.1「注册政策优先」、`docs/prd/auth/oauth.md` §4.1）。
- **一次性凭证**：Google ID Token 有有效期（约 1 小时），过期后验证失败
- **登录同意闸门**：One Tap 属免重定向社交入口，按「社交入口视为同意」规则处理（见 `docs/prd/core/legal-consent-account-deletion.md` §4.1「登录即同意」）：同意缺失或版本过期时，按当前生效版本记录 deemed consent（`ConsentSource::OAuthCallback`）后直接签发完整会话/下游授权码，响应恒含 token 字段、不返回 `consentRequired`/`agreements`/`restrictedSession`；Google 凭据一次性、不可携带同意重放，交互式补全闸门不适用于该入口（与 Apple 原生登录、OAuth 回调直登分支同口径，见 [oauth.md](oauth.md) §4.1 直登分支）
- **共存原则**：One Tap 与跳转式 Google 登录按钮共存，互不影响；用户可通过任一方式登录
- **下游授权码模式绑定**：当请求携带 `downstream_state` 时，必须指向一个已存在、未消费、与当前 realm/client_id/redirect_uri/code_challenge 完整绑定的下游授权事务（与 OAuth brokered redirect 共用校验）

### 4.2 关键状态与异常

- **凭证验证失败**：签名无效、issuer 不符、audience 不匹配、已过期 → 返回认证失败，不创建任何会话或用户
- **Provider 未配置/已禁用**：返回 Provider 未配置错误
- **Google JWKS 不可达**：Herald 无法获取 Google 公钥时返回服务暂时不可用（属基础设施异常，不应静默跳过验证）
- **One Tap 浮层频率**：用户关闭浮层后由 Google SDK 控制不再弹出（Cool-down），Herald 不介入此行为
- **未登录 Google 账号**：浏览器未登录 Google 时浮层不弹出，属正常降级，用户使用其他登录方式
- **邮箱未验证**：Google 凭证中 `email_verified` 为 false 时拒绝创建用户或登录
- **Realm 未开启自动注册**：未注册用户首次通过 One Tap 登录时，若 Realm 注册开关关闭，不创建账号并返回 `409 conflict`（注册未开放），引导用户走显式注册入口；已命中已有用户的登录不受影响

---

## 5. 验收目标

- 第三方应用网站嵌入 One Tap 后，已登录 Google 的用户能看到浮层并一键完成登录，全程无页面跳转
- Herald 后端正确验证 Google 凭证的签名、issuer、audience、expiry，拒绝篡改/伪造/过期的凭证
- 未注册用户通过 One Tap 自动创建 Herald 账号并登录成功（仅在 Realm 已开启自动注册时；未开启时返回 `409 conflict` 并引导至显式注册入口）
- 已有 Herald 账号（邮箱一致）的用户通过 One Tap 登录时关联到已有账号，不产生重复账号
- One Tap 在下游 Code+PKCE 场景中，验证通过后正确签发授权码，第三方应用可正常换取 token
- Herald 自身登录页在 Realm 启用 Google Provider 时弹出 One Tap，一键登录后直接建立会话；第三方 OAuth 下游登录场景下不弹出；GIS 不可用时静默降级、其他登录方式不受影响
- 未配置 Google Provider 的 Realm 返回明确错误

---

## 6. 边界与约束

**适用性**: 适用（API 与前端/交互边界合并陈述；前端包含第三方应用前端与 Herald 自身登录页）

**API / 集成边界:**
- 新增一个 Google One Tap 认证端点，接收 Google ID Token 凭证，返回会话信息或下游授权码跳转地址（JSON 响应携带 `redirectUri` 字段，由第三方前端执行跳转，端点本身不发起 HTTP 重定向）；请求必须携带发起方 Herald Client App 的 `client_id`（必填，非空——直登模式签发的浏览器 token family 绑定到该 Client App，与 Apple 原生登录端点的约束一致）
- 访问控制：该端点为公开端点（无需已认证身份），但必须验证 Google 凭证的有效性作为访问前提
- Realm 数据边界：Google 凭证的 audience 必须与该 Realm 配置的 client_id 一致；用户匹配和创建限定在当前 Realm 内
- 兼容性：与现有 OAuth Code+PKCE 流程（US-TP-001/015/016）兼容，下游授权交易标识机制复用现有实现；与跳转式 Google 登录（US-RU-003）共存
- 安全约束：client_secret 不出现在任何公开响应中；Google 凭证不得被记录在 tracing span 中（遵循现有 OAuth handler 的 instrumentation 治理规范）
- 详细端点契约、参数 schema、状态码矩阵与错误模型不在 PRD 承载范围，下沉到技术设计

**前端 / 交互边界:**
- 页面入口：第三方应用在自身页面中初始化 One Tap（渲染位置由第三方控制）；Herald 自身登录页亦内置 One Tap 入口（仅非下游第三方 OAuth 登录时显示）。浮层本身均由 Google SDK 渲染与定位
- 初始化依赖：第三方前端需从 Herald 公共配置接口获取 Google client_id 来初始化 GIS SDK
- 关键交互：用户看到 One Tap 浮层（由 Google SDK 渲染），点击浮层中的账号 → Google 在浏览器内签发 ID Token → 第三方前端将 Token 发送给 Herald 后端；验证成功 → 第三方前端根据返回结果（session，或携带授权码的 `redirectUri` 跳转地址——由前端自行导航完成下游授权码交接）完成登录
- 状态反馈：验证失败 → 第三方前端显示错误提示（非敏感信息）；用户关闭浮层 → 浮层消失，不影响其他登录方式
- 降级：浏览器未登录 Google / Google SDK 加载失败 / 域名未授权 → One Tap 不可见，页面保留常规登录入口
- 权限可见性：One Tap 浮层的显示条件由 Google SDK 控制（用户需已登录 Google 账号且域名已授权），Herald 不干预

---

## 7. 已确认决策

- 触发位置：One Tap 在第三方应用网站与 Herald 自身登录页均可弹出。初版决策为“仅第三方网站、Herald 仅作后端验证方”，后已扩展至 Herald 登录页（直接会话模式，复用同一端点，不新增配置开关）
- Provider 配置复用：不新增 One Tap 专用配置开关，Realm 启用 Google Provider 即可使用 One Tap
- 用户匹配策略：复用现有跳转式 Google 登录的三级匹配策略（open_id → email → 创建）
- 双模式会话：支持直接 session 模式和下游授权码模式，与现有 SSO 架构一致
- 公开 client_id：client_id 不是密钥（现有跳转流程已通过 auth URL 明文传递），可在公共配置中暴露

---

## 8. 参考资料

- OAuth 第三方登录：[OAuth](oauth.md)（US-RU-003）、`docs/user-stories/auth/third-party-app.md`（US-TP-001/015/016）
- 下游授权码 brokered 流程：[OAuth](oauth.md) §4.1「Herald 作为身份 Broker」
- 用户故事来源见 §1 表格
