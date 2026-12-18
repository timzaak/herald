# 线上 Herald 对接本地开发/测试环境 产品需求文档 (PRD)

**创建时间**: 2026-12-17
**优先级**: P0
**所属域**: integration

---

## 1. 相关用户故事

> 详细故事与验收标准请查看 `docs/user-stories/integration/local-dev-against-online-herald.md`。

| US-ID | 标题 | 优先级 | 来源 |
|-------|------|--------|------|
| US-LDI-001 | 在生产 Herald 中配置本地回调地址并完成 OAuth 登录联调 | P0 | `docs/user-stories/integration/local-dev-against-online-herald.md` |
| US-LDI-002 | 本地浏览器应用跨域对接线上 Herald（自建 UI / JS SDK） | P0 | `docs/user-stories/integration/local-dev-against-online-herald.md` |
| US-LDI-003 | 本地后端应用通过 API Key 与 Server SDK 调用线上 Herald | P0 | `docs/user-stories/integration/local-dev-against-online-herald.md` |
| US-LDI-004 | 明确线上 Herald 对接本地环境的能力边界与受限提示 | P1 | `docs/user-stories/integration/local-dev-against-online-herald.md` |

---

## 2. 范围界定

### 2.1 包含功能

面向集成方开发者「**使用线上（HTTPS）Herald 联调本地（HTTP 回环）开发/测试应用**」的跨环境接入契约与安全边界：

- **OAuth / OIDC 回调支持本地回环地址**：在线上 Herald 的 Client App 中允许登记 `http://localhost:<port>/...`、`http://127.0.0.1:<port>/...`、`http://[::1]:<port>/...` 作为回调地址，并完整走通 Authorization Code + PKCE 登录与换票流程。
- **浏览器跨域（CORS）支持本地回环 HTTP 来源**：Client App 的允许来源白名单对回环主机放行明文 `http://`（精确匹配协议、主机与端口），支持本地前端经 JS 浏览器 SDK 或自建用户 UI 对接线上 Herald。
- **本地后端 Server SDK / API Key 联调隔离**：支持为本地开发/测试环境创建独立 Client App 与作用域隔离的 API Key，与生产 Client App 凭证解耦。
- **与线上 Herald 自身安全基线的显式分层**：明确区分「第三方 Client App 回调 / 跨域来源」与「Herald 自有前端站内重定向 / 服务端外发 Webhook / 自定义域名认领」各自的安全规则，避免在安全加固时误伤本地联调，也避免为本地联调放开高危入口。

### 2.2 不包含功能 (Out of Scope)

- 在线上 Herald 放宽 Outbound Webhook 的 SSRF 防护（回环/内网地址仍禁止；本地调试 Webhook 由开发者自行使用 HTTPS 公网隧道）。
- 在 Client App 允许来源或回调白名单中支持通配符端口或通配符子域名（如 `http://localhost:*`）。
- 独立的「沙箱/测试模式」双套数据隔离环境（开发者可通过独立 Realm 或独立开发 Client App 实现隔离）。
- 放宽线上 Herald 自有前端登录页站内重定向的同源约束（`https://` 页面不得降级到同域 `http://`）。

### 2.3 依赖项

- Client App 管理与白名单校验（[Client App PRD](client-app.md)）
- OAuth 2.0 / OIDC 授权码 + PKCE 流程（[OAuth PRD](/docs/prd/auth/oauth.md)、[OpenID Connect PRD](/docs/prd/auth/openid-connect.md)）
- 跨域 Bearer token 模型与动态 CORS（[自建用户 UI PRD](custom-user-ui.md)、[JS 浏览器 SDK PRD](js-sdk.md)）
- API Key 角色与 Client App 作用域（[API Key 角色 PRD](api-key-roles.md)、[SDK PRD](sdk.md)）
- Outbound Webhook SSRF 防护（[Webhook 事件推送 PRD](webhook-event-push.md)）与自定义域名保留主机保护（[自定义域名 PRD](/docs/prd/core/realm-custom-domain.md)）

---

## 4. 业务规则与状态

### 4.1 业务规则

**1. 回调地址与站内重定向分层规则（不混淆两条路径）**
- **第三方 Client App OAuth 回调（`redirect_uri`）**：遵循 [OAuth PRD](/docs/prd/auth/oauth.md) §4.1/§7 既定决策——应用层校验不区分部署环境，线上生产环境同样允许在白名单中登记 `http://` 与 `https://` 回调（含 `http://localhost:<port>`、`http://127.0.0.1:<port>`、`http://[::1]:<port>`）；安全边界由**白名单精确匹配（协议 + 主机 + 端口 + 路径）+ 一次性 `state`/`code` + PKCE S256** 保障，并拒绝 `javascript:` 与协议相对 URL。
- **Herald 自有前端站内重定向**：Herald 登录页处理站内回跳参数时，对绝对 URL 必须要求与当前页面**完全同源（scheme + hostname + port 一致）**，阻止 `https://` 线上页面被降级重定向到同域 `http://`。该限制仅作用于 Herald 自有页面站内跳转，**不作用于**第三方 Client App 的服务端授权回调跳转。

**2. 浏览器允许来源（Allowed Origins）回环例外规则**
- Client App 的允许来源白名单要求精确的 `scheme + host + optional port`，禁止通配符（`*`）、路径、查询串、片段及用户信息。
- 非回环主机必须使用 `https://`；**回环开发主机（`localhost`、`127.0.0.1`、`[::1]`）允许使用 `http://`**，以便本地开发服务器在不配置本地 TLS 证书的情况下直接跨域对接线上 HTTPS Herald。
- 浏览器认证采用 `Authorization: Bearer` 头而非跨站 Cookie（CORS 不开启凭据透传），从机制上避免本地 `http://localhost` 对接线上 `https://` 时的浏览器跨站 Cookie 限制。

**3. 凭证隔离与开发 Client App 治理规则**
- 线上 Herald 不为本地开发豁免任何鉴权、Realm 隔离或 Client App 作用域检查。
- 推荐开发者为本地开发/测试环境创建**独立的 Client App**（单独配置本地回调地址与本地允许来源，并签发绑定该 App 的专用 API Key），不把本地 `http://localhost` 地址混入生产 Client App 白名单，开发完成后可直接禁用该开发 Client App 或轮换其 API Key 而不影响生产流量。

**4. 显式不支持直连本地 HTTP 的能力（安全底线不退让）**
- **Outbound Webhook 投递目标**：线上 Herald 作为服务端主动外发请求，仍严格禁止指向回环地址、私有网段与链路本地地址（SSRF 防护，见 [Webhook 事件推送 PRD](webhook-event-push.md) §4.1）；本地联调 Webhook 须使用指向本地的 HTTPS 公网隧道。
- **Passkey（WebAuthn）凭证隔离**：按注册来源 RP 严格隔离（见 [自建用户 UI PRD](custom-user-ui.md) §4.1）；本地 `localhost` 上注册的凭证不可迁移或复用到线上生产域名。
- **自定义域名认领**：`localhost` 等平台保留主机禁止被认领为 Realm 自定义域名（见 [自定义域名 PRD](/docs/prd/core/realm-custom-domain.md) §4.1）。

### 4.2 关键状态与异常

- **本地回调地址未精确匹配白名单（端口/路径不一致）** → 线上 Herald 拒绝授权请求并提示无效跳转地址，不签发授权码、不执行跳转。
- **非回环 HTTP 来源或含通配符来源提交保存** → Client App 配置校验拒绝并明确提示仅回环开发主机允许 HTTP、禁止通配符。
- **本地页面来源未登记到 Allowed Origins** → 浏览器拦截跨域响应，JS 浏览器 SDK 返回网络错误并提示排查来源登记。
- **开发专用 Client App 被禁用或 API Key 被轮换** → 绑定该 App 的本地后端 API Key 与浏览器 token 家族立即失效，同 Realm 生产 Client App 不受影响。
- **Webhook 填写本地回环地址** → 配置保存被拒，明确提示不支持回环/内网地址。

---

## 5. 验收目标

- 开发者在线上 HTTPS Herald 的 Client App 中登记 `http://localhost:<port>/callback`（及 `127.0.0.1` / `[::1]`）后，本地应用可完整走通 OAuth Authorization Code + PKCE 登录与换票流程；未登记端口或路径被拒绝。
- 线上 HTTPS Herald 登录页自身站内重定向拒绝同域 `http://` 协议降级，且不影响已登记的第三方本地回调跳转。
- 开发者在线上 HTTPS Herald 的 Client App 允许来源中可成功登记 `http://localhost:<port>`、`http://127.0.0.1:<port>`、`http://[::1]:<port>` 并完成本地跨域登录/刷新/登出；非回环 `http://` 与含 `*` 通配符来源被拒绝。
- 本地后端使用独立开发 Client App 绑定的 API Key 可正常调用线上 Herald 外部 API；禁用该开发 Client App 或轮换其 API Key 后旧凭证立即失效，生产 Client App 不受影响。
- Outbound Webhook 拒绝回环/内网地址、自定义域名拒绝 `localhost`、Passkey 凭证在本地与线上域名间隔离均保持生效。

---

## 6. 边界与约束

**适用性**: 适用（API/集成边界与前端/交互边界合并陈述）

**API / 集成边界:**
- 本 PRD 不引入新的认证协议或绕过开关；所有本地联调均复用既有 Client App 白名单、OAuth PKCE、动态 CORS 与 API Key 作用域机制。
- 后续对重定向安全、CORS 校验或生产环境启动守卫进行安全加固时，必须以本 PRD §4.1 的分层规则为回归边界，不得一刀切禁止 Client App 登记本地回环 `http://` 回调或本地回环允许来源。

**前端 / 交互边界:**
- 管理后台 Client App 配置表单在填写 Redirect URIs 与 Allowed Origins 时，应清晰区分二者校验口径（Allowed Origins 仅回环允许 `http://`、禁止通配符；Redirect URIs 允许 `http://`/`https://` 但须精确匹配）。
- 站内登录页重定向校验与第三方授权 `redirectTo` 跳转保持独立分支，避免站内安全收紧阻断第三方（含本地开发应用）回调。

---

## 7. 已确认决策

- **DEC-ldi-001 · 线上 Herald 正式支持对接本地 HTTP 回环开发/测试环境**（user，2026-12-17）：将「线上 HTTPS Herald 对接本地 `http://localhost` / `127.0.0.1` / `[::1]` 开发测试环境」确立为一等支持场景，并在安全审计/加固中作为明确产品约束保留。理由：开发者在接入 Herald 时高频需要直接用线上实例联调本地服务，无须本地自建完整 Herald 或配本地 TLS；通过精确白名单 + PKCE + 回环限定 CORS + 独立开发 Client App 可在不降低生产安全基线的前提下满足该需求。落点：§2.1、§4.1、§5、§6。重开条件：若产品未来推出独立托管 Sandbox 环境并决定生产实例全面禁止明文 HTTP 回调/来源时重开。
- **DEC-ldi-002 · 站内重定向同源校验与第三方 OAuth 回调白名单分离**（user，2026-12-17）：Herald 自有登录页的站内 `?redirect=` 严格要求同源（禁止 `https://` 降级到同域 `http://`），而第三方 Client App 的本地回环 `http://` 回调继续走后端白名单校验的 `redirectTo` 通道。理由：同时消除线上控制台/账户中心的协议降级风险，又完整保留线上 Herald 对接本地开发/测试环境的能力。落点：§4.1、§5、§6。重开条件：若未来引入自有前端跨源跳转需求时重开。

---

## 8. 参考资料

- 相关 PRD：[Client App 管理](client-app.md)、[OAuth 与第三方集成](/docs/prd/auth/oauth.md)、[OpenID Connect](/docs/prd/auth/openid-connect.md)、[自建用户 UI](custom-user-ui.md)、[JS 浏览器 SDK](js-sdk.md)、[API Key 角色](api-key-roles.md)、[Webhook 事件推送](webhook-event-push.md)、[自定义域名](/docs/prd/core/realm-custom-domain.md)
- 用户故事：`docs/user-stories/integration/local-dev-against-online-herald.md`
