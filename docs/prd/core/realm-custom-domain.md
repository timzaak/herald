# Realm 自定义域名

## 概述与范围

Realm Admin 可为本 Realm 配置自定义登录域名（如 `login.acme.com`），让终端用户在自有域名下访问认证页面以提升信任：系统提供 CNAME 指引，域名保存即生效并统一映射到对应 Realm，Herald 仅对已在某 Realm 注册的域名授权签发 TLS 证书。前端已支持已绑定自定义域名下的无 realm 前缀认证、管理与用户页面（与主域名 `/{realmId}` 前缀入口并存）；自定义域名与主域名属不同来源，各自恢复会话，域名解析不等于跨域登录状态共享。

范围外：Herald 通配子域 `*.herald.com`（验证不足信任假设，已否决）；单独的 DNS TXT 所有权验证 UI 流程（CNAME + ACME 即所有权验证）；自定义域名的多级/通配支持（如 `*.acme.com`，仅精确域名匹配）；邮件发信域定制（SPF / DKIM / DMARC，与登录页域名是两件事）；自定义域名资产审核 / 内容安全审核体系；TLS 证书运维可见性面板（签发/续期状态面板，未来范围）；父子 realm 层级（每个 realm 为平等租户，不引入继承、不修改 realm 数据模型）；框架层 host→realm 路由改写（未来范围，前端入口解析由公开解析查询承载）；自定义域名与 canonical 域的跨域会话共享（当前两域会话不共享，未来范围）；按已解析 Realm 动态校验 CORS origin。

前提依赖：Realm 基础设施与 Realm 隔离；权限管理系统（`settings.manage` 写 / `settings.view` 读，与现有 Realm Config 一致）；White-label 的存储与管理端配置范式（单 hostname 配置项）；现有反向代理层（生产 Caddy）启用 On-Demand TLS 并在签发前询问 Herald 该 hostname 是否已注册并生效；Herald 应用不承担 TLS 终止。

## 业务规则与状态

### 域名配置规则

- **Realm 隔离**：自定义域名属于 Realm 级别，一个自定义域名关联唯一一个 Realm；不同 Realm 的配置相互独立
- **域名全局唯一**：同一精确域名不可被多个 Realm 同时占用；后配置的 Realm 在保存时被拒绝并提示域名已被占用
- **部署保留域名拒绝**：`localhost`、部署 `public_base_url` 主机与 Herald CNAME target 主机（以及可选环境变量 `RESERVED_CUSTOM_DOMAIN_HOSTS` 额外声明的保留主机）是平台基础设施名，租户 claim 这些域名时被拒绝（防止把平台宿主的 realm 解析/白标面/OIDC issuer 重定向到租户 realm）；部署 URL 配置畸形时 fail-closed 禁止全部 claim
- **精确域名匹配**：仅支持精确域名（如 `login.acme.com`），不支持多级/通配域名
- **域名规范化**：hostname 服务端强制小写化、去尾点、拒绝含协议/端口/路径/通配的输入，防止通过大小写或尾点绕过唯一约束；经国际化域名（IDNA）严格模式归一化后存储——Unicode 原文与 Punycode 拼写视为同一域名，跨 Realm 冲突判定按归一化后的值比较
- **权限要求**：仅 Realm Admin（`settings.manage` 写 / `settings.view` 读）可查看和配置本 Realm 的自定义域名；Regular User 无配置入口
- **生效模型**：保存自定义域名配置后立即生效（写入域名注册映射 + 配置项），无草稿/发布两步流程；清空 hostname 保存则移除映射、域名不再生效。配置错误时可直接清空 hostname 或填入正确域名重新保存，立即覆盖生效

### 所有权验证与 TLS

- **所有权验证（简化 BYO）**：无需单独 DNS TXT 所有权验证步骤；CNAME 到 Herald 指定 hostname 即隐含 DNS 控制权证明，ACME 签发挑战进一步验证 DNS 实际指向 Herald，二者组合等价于所有权验证
- **TLS 自动签发**：Herald 为每个已配置且 CNAME 正确生效的自定义域授权签发 TLS 证书；每域 TLS 终止与 ACME 签发/续期由现有反向代理层承担，Herald 应用不承担 TLS 终止
- **未授权域名拒绝**：Herald 仅对已在某 Realm 注册（经认证 Realm Admin 操作）并已保存生效的域名授权签发 TLS；未注册域名不授权签发证书，防止证书滥用与钓鱼
- **证书授权门控查询基准**：授权判定仅以「已配置且启用」为准；CNAME 是否已验证、TLS 是否就绪是面向 Realm Admin 的展示态信息，不纳入授权判定（否则授权与签发形成循环）

### 域名生效状态与链接

- Realm Admin 在配置端可见每个已配置域名的生效状态（CNAME 是否已正确指向 Herald、TLS 是否就绪），以便自助排查未生效原因；域名已配置但 CNAME 尚未正确指向时，该域名 TLS 未就绪，配置端状态显示为未生效
- **按自定义域名生成的链接**：覆盖 OAuth 回调与全部身份邮件/设备码链接面——OAuth 回调的默认 redirect_uri、注册验证邮件、邮箱验证、更换邮箱、找回/重置密码与设备码授权页链接，均优先落在生效的自定义域名上
- **Passkey RP 边界**：passkey 按请求来源与域映射派生 per-realm / per-app RP ID，并校验其归属 realm；canonical 域与自定义域的凭证不互通

## 功能与验收

- Realm Admin 能在管理后台 Settings 页面的「自定义域名」配置入口（与现有各配置 Tab 同级，置于 canonical 域管理后台，realmId 从 UI 上下文获取）为本 Realm 配置并保存自定义登录域名，域名受全局唯一约束保护
- Realm Admin 能看到 CNAME 指引与域名生效状态（CNAME / TLS 是否就绪）
- 尝试配置已被其他 Realm 占用的域名时被拒绝并提示域名已被占用
- 自定义域名保存后，该 hostname 立即写入域名注册映射，证书授权门控据此授权
- 未在任何 Realm 注册的域名不会被 Herald 授权签发 TLS 证书
- 仅 Realm Admin 可见和操作自定义域名配置入口

## API 相关约束

- 接口能力范围：管理端为自定义域名配置的读取与保存（沿用现有 Realm Config 管理端模式，读写均通过 Realm 归属校验）；证书授权查询供反向代理 On-Demand TLS 在签发前询问 Herald 该 hostname 是否已注册并生效，兼作证书滥用门控——仅返回是否授权的结论，不泄露 Realm 身份或其他信息，反代层访问控制由技术设计定义
- **公开无认证的域名解析查询**：供前端 SPA 在自定义域名入口处查表确定目标 realm 与公共配置。仅以请求自身的 Host 头（去端口、按域名规范化规则归一后）为查表键，不提供任何 host 覆盖参数——任意 host→realm 探测只能走共享密钥保护的受信代理询问端点；Host 头缺失或未命中按未找到处理；按客户端 IP 限流以抑制未认证的 host 探测（阈值为运行参数）。域名生效展示状态的自报告置位仅接受受信代理来源的转发信息（直连或未受信对端伪造的转发头不生效，此为 TLS 就绪状态置位的唯一途径，不影响授权判定与路由）。响应按请求 Host 以租户维度选择并禁止跨 Host 共享缓存，防止共享缓存回放他租户配置
- 不引入资产上传接口；详细接口契约、错误模型与反代层授权查询契约在技术设计文档中维护

## 参考资料

- 用户故事：US-CD-001、US-CD-003、US-CD-005（`docs/user-stories/core/realm-custom-domain.md`）
- 相关 PRD：`docs/prd/core/ui-custom.md`（white-label PRD，本能力的配置范式来源）、`docs/prd/core/realm-settings.md`（Realm Config 配置模式基线）、`docs/prd/core/realm.md`、`docs/prd/core/frontend-realm-isolation.md`（自定义域名入口与会话隔离）、`docs/prd/auth/passkey.md`（RP ID 域边界）
- 角色定义：`docs/user-stories/_roles.md`
