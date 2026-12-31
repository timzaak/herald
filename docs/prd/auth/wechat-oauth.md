# 微信 OAuth 集成

## 概述与范围

微信生态作为外部身份接入 Herald：网站应用微信登录（QRconnect，PC 网站扫码登录）与微信小程序登录（code2session），两种 Provider 均可由 Realm Admin 独立配置管理。核心能力：

- 网站应用微信登录（扫码授权，标准三步法流程）
- 微信小程序登录（code2session）
- WeChat OAuth Provider 与 WeChat Mini Program Provider 配置管理
- UnionID 机制支持（同一开放平台账号下的应用间跨应用用户匹配）
- Placeholder 邮箱生成（微信不提供邮箱）

范围外：微信公众号登录（需要不同的 OAuth 流程）；微信支付集成（不涉及支付功能）；微信社交分享功能；微信用户信息解密（如需敏感信息，需要额外开发）。

前提依赖：OAuth 2.0 框架（复用现有 Provider 配置与登录链路，支持 Google、GitHub、Facebook、Apple 等并存）；Realm 隔离机制。

## 业务规则与状态

### UnionID 机制

- 同一开放平台账号下的所有应用，用户的 UnionID 相同；优先使用 UnionID 进行用户匹配
- UnionID 获取条件：应用必须绑定到微信开放平台
- 支持网站应用和小程序之间的跨应用用户匹配；同一用户可以有多个 Provider 记录（wechat、wechat-miniprogram），UnionID 相同
- **同类型重复链接视为成功**：union_id/open_id 匹配到既有用户、但该用户名下同类型（wechat 或 wechat-miniprogram）链接已存在且 open_id 不同（同一人换了另一个应用）时，按成功处理——复用既有链接行完成登录，不落第二行、不向调用方报错（跨应用/换 open_id 重登录幂等）

### Scope 配置

- 网站应用微信登录的 scope 必须是 `snsapi_login`（固定值）；WeChat Mini Program Provider 不需要配置 scope
- UnionID 通过访问用户信息接口获取（网站应用），不是在 scope 中指定

### Email 处理

- 微信不提供邮箱地址，采用占位邮箱策略：优先使用 `{unionid}@wechat.placeholder`（unionid 可用时），降级使用 `{openid}@wechat.placeholder`
- 占位邮箱标记为未验证；在需要邮箱的场景提示用户补充真实邮箱

### 用户匹配优先级（四级：unionid → openid → email → 创建）

1. 优先通过 unionid 查找已存在的用户
2. 如果找不到，通过 openid 查找
3. 如果还找不到，通过 email 查找（占位邮箱以未验证状态落库；provider 未验证邮箱不得用于关联既有账号，唯一例外是完全匹配由已验签 unionid/openid 确定性生成的占位邮箱——用于恢复「账号已创建但 provider link 未落账」的部分首次登录重试，与 `docs/prd/auth/oauth.md`「业务规则与状态」的通用例外一致）
4. 如果还找不到，创建新用户（自动注册受 Realm 注册政策门控：注册关闭时不自动建号，按登录失败处理并引导。注册政策还包括可选的注册邮箱域白名单——微信不提供真实邮箱，建号使用的占位邮箱同样接受白名单检查，配置白名单的 Realm 需将 `wechat.placeholder` 纳入白名单，否则首次微信登录无法建号；与 Apple 原生路径的 `apple.placeholder` 占位域约束一致，见 `docs/prd/auth/support-mobile-apple-login.md`「业务规则与状态」）
5. OAuth 自动创建用户后触发统一注册后事件，可按 Realm 的积分分发规则发放注册积分

### 网站应用微信登录

- 用户点击「微信登录」按钮后，系统生成授权 URL 并重定向到微信授权页面；用户扫码并授权后，微信回调到 Herald 系统并携带 code；系统使用 code 换取 access_token，再获取用户信息（含 unionid）；系统创建或匹配用户并建立会话
- 专用微信授权 URL 入口支持透传已有 `downstream_state`，用于第三方 Client App 的下游 Code+PKCE 授权事务

### 微信小程序登录

- 小程序用户触发微信登录，系统接收小程序发送的授权码，验证授权码并获取用户信息，创建或匹配用户
- 返回访问令牌给小程序用户：该令牌为自签 JWT 中间凭据（不可轮换、无 refresh_token），供下游业务服务换取自身会话，不属于 Herald 浏览器 token family，标准认证中间件不接受该令牌
- 小程序登录入口同样经过登录同意闸门：陈旧同意时响应携带 `consent_required: true` 与当前生效协议摘要、不签发中间凭据，小程序侧向用户展示协议后携带协议确认重新提交登录完成补全；禁用账户仍被拒绝

### Realm Admin 配置管理

- WeChat OAuth Provider 配置项：Client ID（AppID）、Client Secret（AppSecret）、Scope（固定 `snsapi_login`）、Enabled；Redirect URI 无需在 Herald 侧配置存储，回调地址运行时由部署域名/自定义域名派生（租户需在微信开放平台侧登记该回调地址）
- WeChat Mini Program Provider 配置项：Client ID（AppID）、Client Secret（AppSecret）、Enabled
- 操作：创建、查看、编辑、删除、启用/禁用；WeChat OAuth Provider 的 Scope 为固定值不可修改；Mini Program Provider 不需要配置 scope 和 redirect_uri
- 微信小程序不生成浏览器授权 URL，必须调用专用小程序登录端点；经通用 Provider 登录入口发起时：Provider 未配置或已禁用凭据返回 404，已配置但因不生成授权 URL 返回 400

### 与其他 OAuth Provider 的区别

| 特性 | Google/GitHub/Facebook/Apple | WeChat (网站应用) | WeChat Mini Program |
|------|----------------------------|-------------------|---------------------|
| OAuth 流程 | 标准 OAuth 2.0 | 三步法流程 | code2session（非标准） |
| Scope | 可配置多种 scopes | 固定 `snsapi_login` | 不需要 scope |
| UnionID | 无 | 支持（需绑定开放平台） | 支持（需绑定开放平台） |
| Email 提供 | 提供真实邮箱 | Placeholder 邮箱 | Placeholder 邮箱 |
| QR Code | 不需要 | 需要扫码 | 不需要 |

### 安全约束（关键状态与异常）

- state 参数防止 CSRF 攻击（网站应用）
- 网站应用 code 只能使用一次，10 分钟内有效；小程序 js_code 只能使用一次，5 分钟内有效
- Client Secret 不在查询响应中返回；编辑模式下 Client Secret 为可选（留空表示不更新）
- 所有 Provider 配置操作记录审计日志
- 遵守 realm 隔离、权限边界、凭证脱敏和幂等要求；涉及回调时满足回调来源校验、重放防护和错误可恢复性；认证相关流程优先保证成功/失败状态清晰、回跳路径明确、敏感信息不回显，并对首次配置、失效、锁定、重试等场景提供稳定反馈

## 功能与验收

- 网站应用微信扫码登录全流程可正常完成
- 微信小程序登录全流程可正常完成
- UnionID 跨应用匹配正确工作（含换 open_id 重登录幂等复用既有链接）
- Placeholder 邮箱按规则生成（unionid 优先、openid 降级，标记未验证）
- Realm Admin 可独立配置和管理两种 Provider
- 所有安全约束得到满足（一次性凭证、有效期、Secret 不回显、审计）

## API 相关约束

- 复用现有通用 OAuth Provider 能力面（配置管理、登录发起、回调处理）与微信专属登录入口（网站授权 URL、小程序 code2session）；Realm 隔离与凭证脱敏要求全量适用
- 若存在第三方身份提供商回调的详细契约，在技术设计或接口说明中维护，PRD 只保留业务约束和兼容性要求

## 参考资料

- 用户故事：US-OE-001（`docs/user-stories/auth/oauth-extension.md`，Provider 配置管理）、US-RU-003（`docs/user-stories/core/regular-user.md`）、US-WO-001～004（`docs/user-stories/auth/wechat-oauth.md`）
- 相关 PRD：`docs/prd/auth/oauth.md`（通用 Provider 链路与占位邮箱例外）、`docs/prd/auth/support-ldap.md`、`docs/prd/auth/support-mobile-apple-login.md`（外部身份 JIT 与占位邮箱范式应用方）
- 外部参考：微信开放平台文档（网站应用登录流程）、微信小程序登录文档（code2session）
