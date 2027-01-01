# Discord OAuth 登录

## 概述与范围

Discord 作为通用跳转式 OAuth Provider 接入既有链路：Realm Admin 为 Realm 配置并启用 Discord Provider（Client ID、Client Secret、Scopes、Enabled）后，用户在 Herald 登录页看到「Discord」登录按钮，经标准跳转式授权码流程完成 SSO 登录，与现有 Google/GitHub/Facebook/Apple 链路同构。核心能力：

- **Discord 身份映射**：以 Discord 用户唯一标识作为 provider 身份关联键；Discord 无跨应用统一标识，不参与 union 层匹配；显示名取 Discord 的全局显示名（缺失时回退用户名）；头像按 Discord 返回的头像资料展示，无头像时不显示头像
- **邮箱验证语义透传**：Discord 返回的邮箱验证状态如实采信——已验证邮箱可用于关联既有账号与自动建号；未验证邮箱不得关联既有账号、不得自动建号（防接管门控对 Discord 同样生效）
- **email 缺失显式拒绝**：Discord 凭据未携带邮箱时（如 Scopes 配置丢失 email 授权范围）明确拒绝登录并说明原因，不生成占位邮箱
- **既有通用机制全量适用**：用户匹配、注册政策门控（注册关闭不自动建号）、注册邮箱域白名单、登录同意闸门、下游应用 brokered 授权分支、state 一次性校验、per-IP 限流——均与 provider 无关，Discord 自动获得（规则见 `docs/prd/auth/oauth.md`「业务规则与状态」）
- **默认 Scopes**：`identify` 与 `email`（Realm Admin 可调整）

范围外：Discord 专属流程（扫码、Bot、guild/服务器维度身份、Discord 客户端内嵌授权等非标准跳转式能力，如需各自独立立项）；新路由 / 新依赖 / 数据库变更（Discord 完全走现有通用 Provider 登录/回调链路与现有配置存储，不新增端点、外部依赖或数据迁移）；Scopes 白名单强校验（不限制 Discord Provider 的 Scopes 可配置范围，误配以明确错误失败，可诊断可自愈）；占位邮箱与验证标志硬编码（不生成占位邮箱，不硬编码邮箱验证标志——Discord 有真实验证标志，必须透传；Facebook 现已 fail-closed 置为 `false`）；登录页/管理端前端改版（登录按钮、配置表单、Provider 列表均由现有服务端配置与常量驱动自动纳入 Discord，无前端结构改动、不新增 provider 图标或专属词条）。

前提依赖：Realm 与 Provider 配置管理（Discord Provider 配置是 Realm 级资源，依赖现有 Settings → Providers 配置能力）；现有通用 OAuth 登录/回调链路（授权发起、回调处理、一次性 state 管理均复用现有能力）；外部前提（不在本仓库范围）：Realm Admin 须在 Discord Developer Portal 创建 Application、获取 Client ID/Secret，并按本 Realm 的公网回调地址注册 Redirect URI（Discord 要求精确匹配），与其他 provider 接入前提一致。

## 业务规则与状态

### Provider 管理

- Discord 加入可配置 Provider 类型清单，配置字段与其他 provider 一致（Provider Type、Client ID、Client Secret、Scopes、Enabled）
- Discord Provider 为 Realm 级资源，仅 Realm Admin 可管理；可独立启用/禁用，禁用后登录页不显示 Discord 按钮、不参与授权
- 默认 Scopes 为 identify 与 email：identify 是获取 Discord 基本资料的最低要求，email 使 Discord 返回邮箱与验证标志

### 登录与身份匹配

- Discord 登录走现有通用跳转式 Provider 登录/回调链路；回调是经一次性 state 约束的未认证入口，不依赖浏览器既有会话作为关联依据
- 身份匹配按既有顺序：provider 身份（Discord 用户唯一标识）→ 邮箱 → 建号；Discord 无跨应用统一标识，不参与 union 层匹配
- 邮箱命中既有账号时，要求 Discord 返回的邮箱已验证；未验证邮箱不得关联既有账号（防止经 provider 未验证邮箱接管既有密码账号）
- Discord 邮箱验证状态如实采信，不做硬编码改写

### 建号门控

- 自动建号受 Realm 注册政策门控：注册关闭时 OAuth 路径不绕过政策自动建号，返回注册未开放提示，引导用户走显式注册入口；已命中既有用户的关联登录不受此门控影响
- 注册邮箱域白名单配置后，Discord 邮箱域名不在白名单内时建号同样被拒；白名单为空表示不限
- 邮箱未验证的 Discord 凭据同样不得自动建号

### 同意闸门与下游授权

- Discord 登录的第一方直登与下游 brokered 授权分支均执行登录同意闸门，规则与现有 provider 一致：同意缺失或版本过期时不签发会话/授权码，按既有补全路径处理
- 下游应用经 Herald 发起授权时携带的下游事务标识在 Discord 登录中同样适用：认证结果转换为下游授权码，Herald 不为该用户建立自身会话

### 关键状态与异常

- **Provider 状态**：Enabled / Disabled——与其他 provider 一致，禁用后不在登录页展示、不参与授权流程
- **无新增业务状态**：Discord 登录不引入新的账号状态或流程状态；账号状态流转遵循既有规则
- **头像展示异常**：Discord 未提供头像时不显示头像（不物化默认头像）；头像仅为展示字段，异常不影响登录主流程
- **异常处理**（用户可见语义）：凭据未携带邮箱时登录被明确拒绝，错误信息说明邮箱缺失原因（常见于 Scopes 误配丢失 email），不生成占位邮箱；Scopes 误配丢失 identify 时按既有「无法获取用户信息」口径呈现；用户在 Discord 授权页拒绝授权时按既有回调错误分支处理（下游分支携带错误重定向回下游，第一方分支返回统一拒绝体，不签发任何会话或授权码）；Discord API 不可达/限流按既有 provider 故障口径处理，不引入额外重试；state 校验失败/过期提示登录链接已过期，请重新发起登录（与现有 provider 一致）

## 功能与验收

- Realm Admin 可完成 Discord Provider 的完整增删改查与启停，行为与其他 provider 一致
- 配置并启用后登录页出现 Discord 按钮；禁用或删除后按钮消失
- 用户可经 Discord 完成首次登录（自动建号，受注册政策与域白名单门控）与既有账号关联登录（要求已验证邮箱）
- 未验证邮箱、注册关闭、邮箱缺失三类拒绝路径均返回明确的用户可见提示，不静默降级、不生成占位数据
- 下游应用可经 Discord 完成 brokered SSO 授权，与现有 provider 行为一致
- Discord 登录复用既有一次性 state、per-IP 限流与同意闸门，无安全边界放宽
- 配置入口在 Settings → Providers Tab（Provider Type 下拉新增 Discord，表单字段与既有 provider 一致，编辑时 Secret 留空保持不变、前端不回显已存储 Secret）；登录页按钮由服务端返回的已启用 provider 列表驱动，Discord 启用后自动出现；管理端列表与表单由既有常量表驱动自动纳入，交互反馈遵循既有 provider 行为

## API 相关约束

- Discord 登录完全复用现有通用 Provider 登录/回调能力，**不新增任何端点**；Discord 作为 provider 类型值进入既有通用路径的合法取值集
- Provider 配置管理访问控制与其他 provider 一致：Realm 级资源，仅 Realm Admin 可访问
- 回调入口安全属性不变：未认证入口、一次性 state 校验、per-IP 限流；Discord 不引入新的安全边界，也不放宽既有边界
- 公开配置能力（登录页 provider 列表）自动包含已启用的 Discord Provider，前端据此时渲染按钮

## 参考资料

- 用户故事：US-SD-001、US-SD-002（`docs/user-stories/auth/support-discord.md`）；既有通用行为参照：US-OE-001（`docs/user-stories/auth/oauth-extension.md`，Provider 配置管理通用形态）、US-RU-003（`docs/user-stories/core/regular-user.md`）、US-TP-001、US-TP-015（`docs/user-stories/auth/third-party-app.md`，下游授权码流程与 SPA SSO——Discord 在下游授权上下文中同样适用）
- 相关 PRD：`docs/prd/auth/oauth.md`（通用跳转式 Provider 链路、身份匹配与门控语义基线）
- 外部参考：Discord Developer Documentation — OAuth2 与 Users Resource（授权/token 端点、客户端认证、scope 与用户字段语义）
