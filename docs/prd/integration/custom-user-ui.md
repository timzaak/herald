# 自建用户 UI（Custom User UI）

## 概述与范围

集成方可在自家前端（无自家后端）跨域自建终端用户的全套 UI，覆盖未认证身份流程（注册+邮箱验证、登录、找回/重置密码）与登录后完整个人中心（资料、高危安全操作、登出、积分/交易、充值/购买、发票/订阅）。Herald 签发集成方专用的 `CustomUserUi` 浏览器 token 承载跨域调用；页面布局与交互由集成方决定，Herald 不托管这些页面，Herald 自有前端是可选参考实现之一。

范围外：跨域会话 cookie（浏览器 token 不走 cookie，身份解析不读取 cookie，规避 CSRF）；管理员能力对 `CustomUserUi` 开放（管理员 dashboard、RBAC、Realm 配置和用户管理等仍需 `FirstParty` 凭证，此边界不依赖 URL 前缀）；OAuth PKCE 作为自建 UI 登录入口（Authorization Code + PKCE 链路用于签发 `FirstParty` token，仅 Herald 自有前端使用，两类凭证不混用）；publishable key 独立标识用户（浏览器 token 必须用户绑定，不存在匿名 publishable 凭证）；出站 webhook（支付状态由前端轮询查询）；完整 OIDC 标准化接入（独立规划）；服务端静默滑动续期（采用业界标准的旋转 refresh token）；隐藏 iframe silent auth（依赖第三方 cookie）；JWT 本地校验（当前为不透明凭证由服务端校验，JWT 形态属可选演进方向）；官方 JS/浏览器 SDK（由 `docs/prd/integration/js-sdk.md` 承载）；头像编辑（仅复用现有昵称编辑，不新增头像上传或编辑）；refresh token 浏览器集成契约（浏览器存储位置、多标签页并发、网络失败恢复与重试规则由后续集成文档承接；服务端旋转、复用检测、绝对上限和吊销在范围内）。

前提依赖：复用既有注册/登录（含二因素）/找回密码/重置密码/邮箱验证公开端点，跨域开放仅需 CORS 放行 + 身份流程回跳配置；复用既有 Authorization Code + PKCE 换码端点签发 `FirstParty` token；复用既有用户资料、认证器管理、积分、购买、发票和订阅自服务能力（是否允许由用户自服务权限决定，不以路由前缀分类）；复用既有身份解析与鉴权链路（Bearer 分支与凭证类判定）、Client App 实体与自定义域名 host→realm 映射基础设施、CORS 能力（per-Client App 动态谓词）；依赖 Client App 配置扩展、Passkey RP 归属隔离和统一重新认证能力。

## 业务规则与状态

### 凭证类与权限

- **凭证类区分**：浏览器 token 分 `FirstParty` 与 `CustomUserUi` 两类，互不混用。`FirstParty` 只能由内置保留 Client App 经 Authorization Code + PKCE 换取，执行完整 RBAC；`CustomUserUi` 由登录直签。内置保留 Client App 由服务端内部标记判定（管理端仅只读标识内置应用供管理员识别，不接受写入），凭证类判定服务端 fail-closed，不接受请求声明凭证类。
- **switch-client 直签发例外**：已持 `FirstParty` 凭据的调用方可经 switch-client 直签发入口直接取得新 `FirstParty` 凭证家族（不走 PKCE），前置条件缺一不可——调用方当前须已持 `FirstParty` 凭据（`CustomUserUi` 会话不可直跳）并携带与当前会话匹配的活跃 `refresh_token`、目标限定两个内置 client（管理控制台/用户账户中心）且须与当前 client 不同、切往管理台还须持至少一项管理权限（RBAC 资格校验）；新家族有效期不超过源家族剩余寿命，签发后吊销源家族并记录审计。
- **普通 Client App 不升级**：普通 Client App 即便完成 PKCE，换得的是 `CustomUserUi` 类浏览器 token（权限上限与登录直签一致），不升级为 `FirstParty`。
- **用户绑定**：两类浏览器 token 都必须绑定单一登录用户，不可为 realm/client 级凭证。
- **权限上限**：`CustomUserUi` token 只获得明确归类的用户自服务权限（资料/语言偏好/改密码/TOTP/Passkey/注销账号/登出/积分/交易/购买/发票/订阅/订阅取消），管理员能力和未知能力默认拒绝，新增能力必须显式归类；该上限由授权层执行，不依赖 URL 前缀，token 所属用户即使同时拥有管理员角色也不能借该凭证调用管理员能力。`FirstParty` token 执行完整 RBAC，不受该上限约束。
- **数据边界**：浏览器 token 只能访问当前登录用户自己的数据，跨用户访问拒绝；授权依据是主体、Realm、凭证用途与权限上限，不是路径，CORS 不参与权限判定。
- **支付边界**：浏览器 token 只负责发起购买与轮询状态，支付最终确认由支付提供商页面承接。

### 跨域与安全

- **安全姿态**：token 明确进入集成方前端，传输与凭证模型类比业界标准——浏览器持 token + Bearer 头 + 不走跨域 cookie + 旋转 refresh token；XSS 防护与 token 存储策略由集成方前端负责，Herald 通过权限上限、短时效 access token、旋转 refresh token、复用检测和吊销能力限制爆炸半径。
- **origin 精确匹配**：Client App 允许 origin 必须精确、可信，禁止通配或不安全形式；按请求 Origin 动态放行跨域，服务端授权读取最新配置（进程内短时快照）。
- **CORS 非授权边界**：Origin/CORS 只控制浏览器跨域响应；即使 Origin 缺失或可伪造，服务端仍须独立验证 token 的用户、Realm、Client App、用途和权限。
- **CORS 形态**：非通配 origin、不开启凭据透传；认证走 Bearer 头，无需 credentialed 请求。
- **未认证身份端点防护**：注册/登录/找回密码/重置密码/邮箱验证为公开端点，跨域开放后人机验证（Turnstile）按当前请求绑定的 Client App 的配置执行（配置在 Client App 级，见 `docs/prd/core/realm-settings.md`「业务规则与状态」），维持 IP/identifier 限流，不新增 client 维度限流。
- **Passkey RP 隔离**：获准的 Client App HTTPS origin 使用其 host 作为 WebAuthn RP ID，凭证按 RP 保存、查询和验证；Client App origin 之间及与 Herald 原 RP 之间不共享 credential，既有 Passkey 继续归属原 Herald RP。
- **安全回跳**：邮箱验证和密码重置只回跳到 Client App 预登记目标（未登记时回退 Realm 公共 URL）；服务端状态绑定 Realm、Client App 与流程类型，拒绝任意外部回跳地址。

### token 生命周期

- 登录直签：跨域登录成功签发浏览器 token（access + refresh），不设 cookie；二因素流程（TOTP/Passkey）同步支持。
- 旋转 refresh token：短时效 access token（浏览器内存持有）+ 旋转 refresh token（每次刷新换发新 RT、旧 RT 作废）+ 复用检测（旧 RT 再用吊销整个家族）+ refresh token 绝对有效上限。
- 吊销：可即时吊销浏览器 token（access token 或其 refresh token 家族），吊销不误伤同一用户其他正常凭证/会话；OAuth server-side token 不支持撤销（见 `docs/prd/auth/oauth.md`「业务规则与状态」）。

### 高危操作、身份邮件与支付

- **统一重新认证**：修改密码、绑定或移除 TOTP/Passkey、注销账号前必须完成独立的重新认证，可使用账户已绑定的密码、TOTP 或要求用户验证的 Passkey；重新认证结果短时、单次并绑定用户/Client App/目标操作。仅重命名 Passkey 不要求重新认证。
- **注销账号不可逆**：浏览器 token 调用注销账号后，后果（匿名化、取消订阅、清除会话）不可恢复，当前及后续 token 全部失效。
- **身份邮件**：集成方前端以 Client App 上下文发起找回密码（发送重置邮件），邮件中的重置链接落在 Herald 托管的重置页完成新密码提交，重置成功后引导到该 Client App 预登记的重置回跳页；邮件请求的 Client App 无效或已禁用时拒绝启动流程，邮件落地时再次校验绑定状态。

### 关键状态与异常

- 跨域 origin 未配置/不在白名单 → 拒绝跨域请求（覆盖身份端点与用户面）。
- `CustomUserUi` token 请求管理员或未归类能力 → 无论 URL 前缀及用户是否同时拥有管理员角色，均因凭证权限上限而拒绝。
- token 访问非当前用户数据 → 拒绝（身份混淆）。
- access token 过期 → 拒绝并提示需刷新；前端用 refresh token 静默换发后重试，用户不感知。
- refresh token 过期/到达绝对上限/被吊销 → 拒绝刷新，引导重新登录；复用（旧 RT 再次被使用）→ 吊销整个 token 家族，后续刷新全部失败。
- token 被吊销/伪造/凭证类不匹配 → 拒绝并提示未授权/凭证类不匹配。
- 登录密码错误/人机验证失败/限流 → 拒绝登录并返回相应提示。
- 高危操作重新认证失败，或重新认证结果缺少/过期/已消费/目标不匹配 → 拒绝操作且不消费无效结果，要求重新完成认证。
- Client App 被禁用 → 拒绝其新身份流程并吊销其浏览器 token 家族（与既有 API Key 联动一致），不影响其他 Client App。
- Passkey 来自其他 RP → 当前 Client App 不返回、不使用该 credential；没有当前 RP credential 时走既有密码/TOTP 回退。
- 身份邮件回跳未登记 → 流程照常启动，邮件落地时回退 Realm 公共 URL（回退目标仍由服务端控制，不接受请求提供的任意 URL）。

## 功能与验收

- 集成方前端（可使用官方 JS 浏览器 SDK 封装认证生命周期，或用标准 Bearer 自行实现）在无自家后端的情况下完成注册→邮箱验证→登录→个人中心全套流程；邮箱验证完成后引导到该 Client App 预登记的验证结果页。
- 登录签发 `CustomUserUi` 浏览器 token（非 cookie）；access token 到期可静默刷新；refresh token 到绝对上限需重新登录；旧 refresh token 复用导致整个 token 家族被吊销。
- 资料查看（邮箱/昵称/状态/语言偏好）与昵称、语言偏好编辑可用（语言偏好更新入口见 `docs/prd/core/i18n.md`，US-I18N-004）；高危安全操作（改密码、TOTP/Passkey 管理、注销账号）跨域可完成，缺少有效重新认证时全部拒绝；登出吊销当前浏览器 token 及其 refresh token 家族。
- 积分余额（按账户分组）与交易历史可查看；购买选项（套餐/价目）可查看、购买可发起、支付状态可轮询；发票列表/详情、申请开票、我的订阅与自助取消订阅可用（取消调用 Provider 接口，本地状态经 webhook 回调更新，管理端不直接取消）。
- 未配置为允许 origin 的域名跨域请求被拒绝（覆盖身份端点与用户面）。
- `CustomUserUi` token 请求管理员或未归类能力被拒绝，包括 token 所属用户拥有管理员角色的情况；用 token 访问非当前用户数据被拒绝。
- 注销账号需明确确认不可逆；完成后该用户全部 token 失效且账户不可恢复。
- 不同 Client App origin 的 Passkey 相互隔离，既有 Herald RP credential 不被扩展到其他 RP。
- 找回密码/邮箱验证只引导到对应 Client App 预登记页面，任意回跳 URL 被拒绝。
- 禁用 Client App 后，其新身份流程和既有浏览器 token 立即失败，其他 Client App 不受影响。
- `FirstParty` token 只能由内置保留 Client App 经 PKCE 换得，或经满足前置条件的 switch-client 直签发取得；普通 Client App 即便完成 PKCE 也不升级为 `FirstParty`。
- token 失效时引导重新登录；origin 未配置、权限不足、Passkey RP 不匹配或需要重新认证时返回可区分的错误。

## API 相关约束

- 访问控制原则：浏览器 token 绑定用户、Realm、Client App 和凭证用途；身份解析接受 Bearer 头并按凭证类产出身份与上下文，不依赖 cookie session；业务处理继续执行当前用户/Realm/RBAC 检查，授权层额外执行 `CustomUserUi` 凭证权限上限，新增能力默认拒绝。
- 责任边界：token 进入前端后的 XSS 防护与存储策略由集成方前端负责；refresh token 的浏览器存储位置、并发与失败恢复契约由后续集成文档承接。
- 端点清单、参数 schema、状态码矩阵与迁移细节不在 PRD 承载范围，下沉到技术设计。

## 参考资料

- 用户故事：US-CUI-001～009（`docs/user-stories/integration/custom-user-ui.md`，本组故事只验收「跨域自建 UI」集成维度，不复制既有故事验收内容）；既有能力基线（同一业务能力、Herald 内部前端经凭证授权调用）：US-RU-001/002/004/005/007/014（`docs/user-stories/core/regular-user.md`）；US-TO-002/003/004/005（`docs/user-stories/auth/totp.md`）；US-PK-004～009（`docs/user-stories/auth/passkey.md`）；US-PU-001/002（`docs/user-stories/billing/points-user.md`）；US-CB-005/006（`docs/user-stories/billing/credit-bucket.md`）；US-PU-006（`docs/user-stories/billing/points-package-purchase.md`）；US-IV-008/011（`docs/user-stories/billing/invoice.md`）；US-BI-006/009（`docs/user-stories/billing/subscription.md`）；US-TP-015/016（`docs/user-stories/auth/third-party-app.md`，该组保留「后端换码」原义，浏览器 token 路线见本 PRD）
- 近名区分：`docs/prd/core/ui-custom.md`（White-label）定义 Herald 托管的登录/注册等 auth 流页面的品牌化；本 PRD 定义集成方在自家前端实现终端用户 UI、以浏览器 token 调用 Herald——后者改的是 Herald 页面的外观，前者界面由集成方自己实现
- 相关 PRD：`docs/prd/auth/oauth.md`（server-side token 撤销边界）、`docs/prd/integration/js-sdk.md`（官方 JS 浏览器 SDK）、`docs/prd/integration/sdk.md`、`docs/prd/integration/client-app.md`、`docs/prd/core/users.md`、`docs/prd/core/i18n.md`（语言偏好更新入口）、`docs/prd/core/realm-settings.md`（Turnstile 配置归属）、`docs/prd/core/ui-custom.md`（White-label）、`docs/prd/billing/points.md`、`docs/prd/billing/credit-bucket.md`、`docs/prd/billing/points-package-purchase.md`、`docs/prd/billing/subscription.md`、`docs/prd/billing/invoice.md`、`docs/prd/auth/totp.md`、`docs/prd/auth/passkey.md`
