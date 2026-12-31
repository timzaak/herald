# OpenID Connect 最小兼容层

## 概述与范围

Herald 提供最小化 OpenID Connect 兼容身份层，叠加在既有 OAuth Authorization Code + PKCE 流程之上：第三方仅凭 issuer 地址即可把 Herald 作为标准 OIDC 登录选项，Grafana、Vault 等开箱即用工具零 SDK 接入。核心能力：

- OIDC 发现：仅凭 issuer 地址发现授权端点、令牌端点、用户信息能力、验签公钥位置与支持的算法（标准 OIDC discovery）
- 验签公钥发布（JWKS）：公开 OIDC 验签公钥，供客户端本地验签
- 身份令牌签发：授权流程携带 openid 语义时，令牌响应附带可本地验签的 id_token（含稳定用户标识、邮箱与验证状态、昵称等标准身份声明，回显授权请求的 nonce）
- 用户身份资料查询（userinfo）：客户端用访问令牌获取当前用户标准身份资料
- 签名密钥轮换：经公开公钥发布自动生效，保留旧公钥重叠期，对已接入客户端透明

产品定位：维持 SaaS 底座定位，不进入完整身份平台赛道——仅检测 openid 语义，不建 scope/consent 体系（差异化重心在计费与积分，完整身份平台是独立品类）；第三方接入边界由「仅为 Herald 开发的应用」扩展为「任意标准 OIDC 客户端亦可接入」。

范围外：OIDC scope 管理与用户主动同意授权页（不做 OIDC scope 级同意页，授权同意沿用 `docs/prd/auth/oauth.md` 的 Client App 级同意页；身份声明采用最小固定集）；OAuth client_credentials（M2M 机器对机器授权，独立候选 feature）；标准化 refresh token（令牌刷新沿用现状：server-side token 不支持刷新，浏览器 token 走既有轮换机制）；RP 发起的登出与 front/back-channel logout；完整身份平台能力（细粒度 scope 体系、动态客户端注册、CIBA 等）；SAML 2.0、SCIM 2.0（独立 feature）；Herald 作为 OIDC Client 对接上游 IdP 的能力变化（现有 Provider 登录维持不变）。

前提依赖：既有 OAuth Authorization Code + PKCE 流程（OIDC 身份层叠加其上）；Client App 系统（client 身份识别与 redirect_uri 白名单沿用）；登录同意闸门（见 `docs/prd/core/legal-consent-account-deletion.md`）与二次认证（TOTP / Passkey / Step-up）；用户状态机（WaitVerified / Normal / Forbidden / Deleted）；签名密钥管理能力（平台级密钥底座，密文静态存储）。

## 业务规则与状态

### 接入与发现

- OIDC 能力随 Client App 模型存在，不设独立 OIDC 开关：Realm 内已注册且启用的 Client App 即可被标准客户端使用；管理控制台无新增配置界面
- issuer 采用路径式形态并标识 Realm，发现、公钥、userinfo 能力挂同一 Realm 路径前缀，发现 URL 按 OIDC 标准 append 语义拼接；issuer 由 Realm 的公开访问地址派生（Realm 启用自定义域名时使用自定义域名，否则使用站点公开地址），域名切换后 issuer 随之切换
- 发现配置必须与 Realm 一一对应；issuer 指向不存在的 Realm 时发现失败，不返回部分配置，也不静默回退到默认配置
- Client App 禁用后，其 OAuth/OIDC 授权请求全部拒绝（沿用既有规则，实时生效）
- 既有 OAuth 安全规则全部继承：redirect_uri 精确匹配白名单、state 与授权码一次性、PKCE S256、未认证端点 per-IP 限流、账号禁用拒绝、登录同意闸门

### 身份令牌（id_token）

- 仅当授权请求携带 openid 语义时签发 id_token；不含 openid 语义的既有请求响应保持不变（兼容性硬约束：既有 Herald SDK、Ext API、Device Code、浏览器 token 等接入方式回归不变，新增能力不得改变既有 OAuth 端点在非 openid 请求下的行为契约，响应字段仅增量出现，不引入新令牌类型）
- openid 检测只认区分大小写的 `openid` scope token；其余 scope token 一律透传不解析不拒绝
- id_token 的签发时机与授权码一致，同受登录同意闸门约束：同意缺失或版本过期时不签发（登录即同意规则对 OIDC 不豁免，见 `docs/prd/core/legal-consent-account-deletion.md`「业务规则与状态」）
- id_token 声明使用最小固定集：稳定用户标识（sub）、签发者、受众（Client App）、有效期、签发时间、邮箱与验证状态、昵称、nonce 回显（如授权请求携带）；昵称为条件字段——取自用户 profile 行，profile 缺失或未设置昵称时省略该 claim（不回显空昵称；discovery 的 `claims_supported` 仍无条件广告）；不透出管理侧内部字段
- 授权请求携带 nonce 时回显到 id_token（协议安全参数，供客户端绑定请求防重放）
- 用户账号处于禁用/删除状态时不签发任何令牌（openid 路径在令牌交换时复查用户状态）
- TOTP、Passkey 等二次认证与授权码流程的既有组合在 OIDC 场景下行为不变；全部登录支路（密码、TOTP、Passkey、LDAP、社交登录 broker）均透传 openid 语义
- 令牌交换兼容标准请求编码：既接受标准 OAuth 表单编码请求体（RFC 6749，标准 OIDC 客户端默认形态），也兼容既有 JSON 请求体，双方行为不变

### 用户身份资料（userinfo）

- 查询需携带有效访问令牌，且该令牌须来自携带 openid 语义的授权流程：令牌无效、过期或已撤销时拒绝（401 语义）；令牌有效但流程未请求 openid 语义时同样拒绝（403 语义），不返回任何资料——身份资料只服务 openid 语义授权的凭证；两类拒绝响应都不携带任何身份资料细节（差异信息不泄露）
- 返回资料与 id_token 身份声明一致（同源同值），邮箱验证状态如实呈现，不虚报已验证
- 同时支持标准 userinfo 的 GET 与 POST 两种查询方式
- 响应禁止缓存（身份资料不得被中间层存储后服务给其他用户）

### 签名密钥

- id_token 以 RS256 签名；签名密钥为 Realm 无关的平台级资产（Realm 隔离由 issuer 与受众校验保证，per-realm 密钥的运维负担不成比例）
- 验签公钥公开可发现（JWKS），只暴露公钥与非敏感元数据（包含全部 Active 与重叠期 Retained 密钥的公钥）；私钥以密文静态存储，仅公开公钥部分
- 密钥轮换时新密钥即时生效，旧公钥保留 7 天重叠期；重叠期内旧令牌仍可验签
- 轮换为运维侧内部操作，纳入审计；并发轮换冲突时后到者明确失败
- 密钥状态：Active（签名并发布）/ Retained（重叠期只发布）/ Retired（不再发布）——轮换后旧密钥进入 Retained，重叠期满转 Retired 并从公开公钥集中移除（落库转态在下一次轮换时统一清理；JWKS 发布按保留期时间戳实时过滤，过期即不再发布，两者发布行为等效）

### 审计与可观测

- OIDC 身份令牌签发、密钥轮换纳入既有审计链路，与既有 OAuth 授权审计同级
- OIDC 未认证端点纳入既有 per-IP 速率限制体系（与授权、令牌端点同级治理），超限返回限流错误

## 功能与验收

- 标准 OIDC 客户端（如 Grafana 类工具）仅凭 issuer 配置完成「发现 → 登录 → 本地验签 → 获取用户资料」全流程，零 Herald SDK、零私有文档
- 授权请求不含 openid 语义时，既有 OAuth 客户端与 Herald SDK 的行为与接入前完全一致（零回归）
- 禁用用户、禁用 Client App、白名单外回调在 OIDC 场景下同样被拒绝
- 邮箱验证状态在 id_token 与 userinfo 中如实呈现
- 密钥轮换后新登录正常验签，重叠期内旧令牌仍可验签
- 同意闸门缺失时不签发 id_token，补全同意后重新登录可完成
- Herald 登录/授权页无新增用户交互：OIDC 授权请求经既有 OAuth 上下文透传机制进入登录页，登录完成后跳回逻辑不变，用户看到的登录体验与既有第三方授权登录一致（含 TOTP/Passkey/同意闸门等既有环节）
- 文档站提供标准 OIDC 客户端接入指引（issuer 配置示例、Grafana 类工具接入说明、密钥轮换运维说明）

## API 相关约束

- 新增对外能力均为只读/签发类：发现与验签公钥为公开能力（无用户级敏感数据），userinfo 为访问令牌保护的只读能力，令牌响应为既有令牌交换能力的增量
- 发现文档与 JWKS 响应带公开缓存头：内容按 Realm/issuer 维度稳定，允许标准客户端与中间层短暂缓存；userinfo 响应禁止缓存（no-store）
- 遵循 Realm 隔离模型：issuer 标识 Realm，发现、签发、userinfo 均不得跨 Realm（userinfo 在服务端强制令牌所属 Realm 与路径 Realm 一致）
- 协议接口遵循 OIDC 标准语义（发现文档字段、JWKS 公钥结构、userinfo 查询方式、scope token 大小写敏感）；令牌端点的公共客户端属性（不校验 client secret）在发现文档中如实声明

## 参考资料

- 用户故事：US-OC-001～004（`docs/user-stories/auth/openid-connect.md`）；US-TP-001、US-TP-015、US-TP-016（`docs/user-stories/auth/third-party-app.md`）；US-TP-008、US-TP-010（`docs/user-stories/auth/client-app-settings.md`）；US-RU-008、US-RU-010（`docs/user-stories/core/regular-user.md`，复用既有授权码与 Client App 语义）
- 相关 PRD：`docs/prd/auth/oauth.md`（OIDC 身份层叠加于其授权码流程之上，不改变该 PRD 任何既有规则；其范围外的 scope 边界对 OIDC 层同样适用）、`docs/prd/core/legal-consent-account-deletion.md`（登录同意闸门对 OIDC 授权不豁免）、`docs/prd/auth/totp.md`、`docs/prd/auth/passkey.md`（二次认证与 OIDC 授权流程的既有组合行为不变）
- 接入指引（文档站）：`docs-web/content/docs/integration/oidc.mdx`（中英双语）
