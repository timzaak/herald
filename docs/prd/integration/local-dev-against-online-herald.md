# 线上 Herald 对接本地开发/测试环境

## 概述与范围

面向集成方开发者「使用线上（HTTPS）Herald 联调本地（HTTP 回环）开发/测试应用」的场景：线上 Herald 把本地回环 OAuth 回调地址、本地回环 HTTP 跨域来源、独立开发 Client App 与作用域隔离的 API Key 作为一等支持能力，并与 Herald 自身安全基线显式分层——既避免安全加固误伤本地联调，也避免为本地联调放开高危入口。

范围外：放宽 Outbound Webhook 的 SSRF 防护（回环/内网地址仍禁止，本地调试 Webhook 由开发者自行使用 HTTPS 公网隧道）；在允许来源或回调白名单中支持通配符端口或通配符子域名（如 `http://localhost:*`）；独立的「沙箱/测试模式」双套数据隔离环境（开发者可通过独立 Realm 或独立开发 Client App 实现隔离）；放宽 Herald 自有前端登录页站内重定向的同源约束（`https://` 页面不得降级到同域 `http://`）。

前提依赖：Client App 管理与白名单校验（`docs/prd/integration/client-app.md`）；OAuth 2.0 / OIDC 授权码 + PKCE 流程（`docs/prd/auth/oauth.md`、`docs/prd/auth/openid-connect.md`）；跨域 Bearer token 模型与动态 CORS（`docs/prd/integration/custom-user-ui.md`、`docs/prd/integration/js-sdk.md`）；API Key 角色与 Client App 作用域（`docs/prd/integration/api-key-roles.md`、`docs/prd/integration/sdk.md`）；Outbound Webhook SSRF 防护（`docs/prd/integration/webhook-event-push.md`）与自定义域名保留主机保护（`docs/prd/core/realm-custom-domain.md`）。

## 业务规则与状态

### 回调地址与站内重定向分层

- **第三方 Client App OAuth 回调（`redirect_uri`）**：应用层校验不区分部署环境，线上生产环境同样允许在白名单中登记 `http://` 与 `https://` 回调（含 `http://localhost:<port>`、`http://127.0.0.1:<port>`、`http://[::1]:<port>`，口径见 `docs/prd/auth/oauth.md`「业务规则与状态」）；安全边界由白名单精确匹配（协议 + 主机 + 端口 + 路径）+ 一次性 `state`/`code` + PKCE S256 保障，并拒绝 `javascript:` 与协议相对 URL。
- **Herald 自有前端站内重定向**：登录页处理站内回跳参数时，对绝对 URL 必须要求与当前页面完全同源（scheme + hostname + port 一致），阻止 `https://` 线上页面被降级重定向到同域 `http://`。该限制仅作用于 Herald 自有页面站内跳转，不作用于第三方 Client App 的服务端授权回调跳转；站内重定向校验与第三方授权 `redirectTo` 跳转保持独立分支。

### 允许来源回环例外

- Client App 的允许来源白名单要求精确的 `scheme + host + optional port`，禁止通配符、路径、查询串、片段及用户信息。
- 非回环主机必须使用 `https://`；回环开发主机（`localhost`、`127.0.0.1`、`[::1]`）允许使用 `http://`，本地开发服务器无须配置本地 TLS 证书即可跨域对接线上 HTTPS Herald。
- 浏览器认证采用 `Authorization: Bearer` 头而非跨站 Cookie（CORS 不开启凭据透传），从机制上避免本地 `http://localhost` 对接线上 `https://` 时的浏览器跨站 Cookie 限制。

### 凭证隔离与开发 Client App 治理

- 线上 Herald 不为本地开发豁免任何鉴权、Realm 隔离或 Client App 作用域检查。
- 开发者为本地开发/测试环境创建独立 Client App（单独配置本地回调地址与本地允许来源，并签发绑定该 App 的专用 API Key），不把本地 `http://localhost` 地址混入生产 Client App 白名单；开发完成后可直接禁用该开发 Client App 或轮换其 API Key 而不影响生产流量。

### 安全底线（不因本地联调退让）

- **Outbound Webhook 投递目标**：线上 Herald 作为服务端主动外发请求，仍严格禁止指向回环地址、私有网段与链路本地地址（SSRF 防护，见 `docs/prd/integration/webhook-event-push.md`「业务规则与状态」）；本地联调 Webhook 须使用指向本地的 HTTPS 公网隧道。
- **Passkey（WebAuthn）凭证隔离**：按注册来源 RP 严格隔离（见 `docs/prd/integration/custom-user-ui.md`「业务规则与状态」）；本地 `localhost` 上注册的凭证不可迁移或复用到线上生产域名。
- **自定义域名认领**：`localhost` 等平台保留主机禁止被认领为 Realm 自定义域名（见 `docs/prd/core/realm-custom-domain.md`「业务规则与状态」）。
- **回归边界**：本能力不引入新的认证协议或绕过开关，所有本地联调均复用既有 Client App 白名单、OAuth PKCE、动态 CORS 与 API Key 作用域机制；后续对重定向安全、CORS 校验或生产环境启动守卫进行安全加固时，必须以上述分层规则为回归边界，不得一刀切禁止 Client App 登记本地回环 `http://` 回调或本地回环允许来源。

### 关键状态与异常

- 本地回调地址未精确匹配白名单（端口/路径不一致）→ 线上 Herald 拒绝授权请求并提示无效跳转地址，不签发授权码、不执行跳转。
- 非回环 HTTP 来源或含通配符来源提交保存 → Client App 配置校验拒绝并明确提示仅回环开发主机允许 HTTP、禁止通配符。
- 本地页面来源未登记到允许来源 → 浏览器拦截跨域响应，JS 浏览器 SDK 返回网络错误并提示排查来源登记。
- 开发专用 Client App 被禁用或 API Key 被轮换 → 绑定该 App 的本地后端 API Key 与浏览器 token 家族立即失效，同 Realm 生产 Client App 不受影响。
- Webhook 填写本地回环地址 → 配置保存被拒，明确提示不支持回环/内网地址。

## 功能与验收

- 在线上 HTTPS Herald 的 Client App 中登记 `http://localhost:<port>/callback`（及 `127.0.0.1`、`[::1]`）后，本地应用可完整走通 OAuth Authorization Code + PKCE 登录与换票流程；未登记端口或路径被拒绝。
- 线上 HTTPS Herald 登录页自身站内重定向拒绝同域 `http://` 协议降级，且不影响已登记的第三方本地回调跳转。
- 在允许来源中登记 `http://localhost:<port>`、`http://127.0.0.1:<port>`、`http://[::1]:<port>` 后，本地前端可完成跨域登录/刷新/登出（经 JS 浏览器 SDK 或自建 UI）；非回环 `http://` 与含 `*` 通配符来源被拒绝。
- 本地后端使用独立开发 Client App 绑定的 API Key 可正常调用线上 Herald 外部 API；禁用该开发 Client App 或轮换其 API Key 后旧凭证立即失效，生产 Client App 不受影响。
- 管理后台 Client App 配置表单在填写 Redirect URIs 与 Allowed Origins 时清晰区分二者校验口径（Allowed Origins 仅回环允许 `http://`、禁止通配符；Redirect URIs 允许 `http://`/`https://` 但须精确匹配）。
- Outbound Webhook 拒绝回环/内网地址、自定义域名拒绝 `localhost`、Passkey 凭证在本地与线上域名间隔离均保持生效。

## 参考资料

- 用户故事：US-LDI-001～004（`docs/user-stories/integration/local-dev-against-online-herald.md`）
- 相关 PRD：`docs/prd/integration/client-app.md`、`docs/prd/auth/oauth.md`、`docs/prd/auth/openid-connect.md`、`docs/prd/integration/custom-user-ui.md`、`docs/prd/integration/js-sdk.md`、`docs/prd/integration/api-key-roles.md`、`docs/prd/integration/sdk.md`、`docs/prd/integration/webhook-event-push.md`、`docs/prd/core/realm-custom-domain.md`
