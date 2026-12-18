# 线上 Herald 对接本地开发/测试环境 用户故事

> 角色定义参考 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)。
>
> 本组故事表达「开发者不自建本地 Herald 实例，直接使用线上（HTTPS）Herald 联调本地开发/测试应用」的端到端接入体验与安全边界。各基础能力本身的详细验收仍归属对应主题故事（如 [OAuth 应用](/docs/user-stories/auth/third-party-app.md)、[Client App 设置](/docs/user-stories/auth/client-app-settings.md)、[自建用户 UI](custom-user-ui.md)、[JS 浏览器 SDK](js-sdk.md)、[Webhook 事件推送](webhook-event-push.md)），本组聚焦跨「线上 HTTPS Herald ↔ 本地 HTTP 开发环境」这一联调场景的契约与边界。

## 用户故事

### 故事 1：在生产 Herald 中配置本地回调地址并完成 OAuth 登录联调 [US-LDI-001]

**优先级**: P0

**【用户故事】**
**作为**：第三方应用开发者（含兼具 Realm 管理员权限的租户开发者，详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在线上 HTTPS Herald 的 Client App 中登记本地开发/测试回调地址（如 `http://localhost:5173/callback` 或 `http://127.0.0.1:3000/callback`），并完成完整的授权码登录回跳
**从而**：无需在本地部署整套 Herald，即可直接验证登录、授权同意与令牌换取流程

**【验收标准】**

> 验收标准只描述用户动作与可见结果，不写 API 路径、数据表、字段变更、技术实现步骤。

**场景 1：登记本地回环回调地址并成功回跳**
```gherkin
Given 开发者在线上 HTTPS Herald 中拥有一个用于开发联调的 Client App
When 开发者在该 Client App 的跳转地址白名单中添加本地回环回调地址（如 "http://localhost:5173/callback"）并保存
And 本地前端向线上 Herald 发起授权登录，测试用户完成认证
Then 线上 Herald 验证回调地址精确命中白名单后，携带授权码安全跳转回 "http://localhost:5173/callback"
And 本地应用可用授权码与 PKCE 校验完成令牌换取
```

**场景 2：未登记的本地端口或路径被拒绝**
```gherkin
Given Client App 仅登记了 "http://localhost:5173/callback"
When 本地应用使用不同端口（如 "http://localhost:5174/callback"）或未登记路径发起授权请求
Then 线上 Herald 拒绝该授权请求并提示跳转地址无效，不发生跳转
```

**场景 3：线上 Herald 自身登录页站内跳转不因支持本地联调而降级**
```gherkin
Given 用户正在访问线上 HTTPS Herald 自身登录页（非第三方 Client App 授权回调）
When 链接携带指向线上 Herald 同域名但协议降级为 "http://" 的站内跳转参数
Then Herald 拒绝该降级跳转并回退到默认安全页面
And 第三方 Client App 已登记的本地回调流程不受影响
```

---

### 故事 2：本地浏览器应用跨域对接线上 Herald（自建 UI / JS SDK） [US-LDI-002]

**优先级**: P0

**【用户故事】**
**作为**：第三方应用开发者（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在本地 `http://localhost:<port>`、`http://127.0.0.1:<port>` 或 `http://[::1]:<port>` 启动前端页面时，只需在线上 Herald 的 Client App 允许来源中登记该本地地址，即可通过浏览器 SDK 或自建 UI 调用认证与用户自服务能力
**从而**：在本地开发服务器无需配置自签名 HTTPS 证书，也能直接联调登录、刷新与登出流程

**【验收标准】**

**场景 1：登记本地回环 HTTP 来源并跨域登录成功**
```gherkin
Given 开发者在线上 HTTPS Herald 的 Client App 允许来源中登记了 "http://localhost:5173"
When 开发者在本地 "http://localhost:5173" 页面初始化浏览器 SDK 并发起登录
Then 浏览器跨域请求被放行，用户可完成登录、静默刷新与登出
```

**场景 2：非回环 HTTP 来源被拒绝登记**
```gherkin
Given 开发者正在编辑线上 Herald 的 Client App 允许来源
When 开发者尝试添加非回环的明文 HTTP 来源（如 "http://dev.example.com"）或含通配符的来源（如 "http://localhost:*"）
Then 系统拒绝保存并提示仅回环开发地址允许使用 HTTP、且不允许通配符
```

**场景 3：未登记的本地来源跨域失败**
```gherkin
Given 本地页面运行在 "http://localhost:4173"，但该来源未登记在 Client App 允许来源中
When 本地页面向线上 Herald 发起认证请求
Then 浏览器拒绝跨域响应，开发者可依据错误提示排查来源配置
```

---

### 故事 3：本地后端应用通过 API Key 与 Server SDK 调用线上 Herald [US-LDI-003]

**优先级**: P0

**【用户故事】**
**作为**：第三方应用开发者（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：为本地开发/测试环境创建独立的 Client App 与绑定该 Client App 的 API Key，在本地后端通过官方 Server SDK 调用线上 Herald 的权限检查、用户、订阅与积分能力
**从而**：在本地完整联调业务后端逻辑，同时将开发凭证与生产 Client App 隔离、随时可禁用或轮换

**【验收标准】**

**场景 1：使用独立开发 Client App 的 API Key 完成后端联调**
```gherkin
Given 开发者在线上 Herald 中创建了专用开发 Client App 及其绑定的 API Key
When 开发者在本地后端通过 Server SDK 配置线上 Herald 地址与该 API Key，并发起权限检查或用户查询
Then 线上 Herald 按该 API Key 绑定的 Realm 与 Client App 作用域返回结果
```

**场景 2：开发联调结束后停用或轮换凭证即时生效**
```gherkin
Given 本地开发后端持有开发专用 Client App 的 API Key
When 管理员在线上 Herald 禁用该开发 Client App 或轮换该 API Key
Then 本地后端继续使用旧凭证发起的请求立即被拒绝，不影响同 Realm 下生产 Client App 的正常服务
```

---

### 故事 4：明确线上 Herald 对接本地环境的能力边界与受限提示 [US-LDI-004]

**优先级**: P1

**【用户故事】**
**作为**：第三方应用开发者（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：清楚知晓哪些能力无法直接指向本地未公网可达的 HTTP 地址（如 Outbound Webhook、Passkey 凭证跨源、自定义域名认领），并在误配置时得到明确拒绝与替代指引
**从而**：不会误把安全防护当成故障，也不会为了本地联调去削弱线上环境的安全基线

**【验收标准】**

**场景 1：Webhook 订阅地址拒绝本地回环与内网地址**
```gherkin
Given 开发者在线上 Herald 配置 Outbound Webhook 订阅
When 开发者填写 "http://localhost:8080/webhook" 或 "http://127.0.0.1:8080/webhook" 并保存
Then 系统拒绝保存并提示不支持回环或内网地址（本地联调 Webhook 须使用 HTTPS 公网隧道地址）
```

**场景 2：自定义域名认领拒绝 localhost 等平台保留主机**
```gherkin
Given 管理员在线上 Herald 配置 Realm 自定义域名
When 管理员尝试认领 "localhost" 作为自定义域名
Then 系统拒绝该认领请求
```

**场景 3：Passkey 凭证在本地与线上域名之间保持隔离**
```gherkin
Given 测试用户已在本地 "http://localhost:5173" 为某 Client App 注册了 Passkey
When 该用户访问线上生产域名 "https://app.example.com" 登录同一账号
Then 本地注册的 Passkey 不会在线上域名出现或被复用，两者凭证按来源严格隔离
```

---

> 业务规则的唯一定义点是 PRD §4：[docs/prd/integration/local-dev-against-online-herald.md](/docs/prd/integration/local-dev-against-online-herald.md)。
