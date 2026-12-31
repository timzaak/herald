# MCP Server

## 概述与范围

面向 AI agent 客户端的 Herald MCP 服务：一个公网可接入的 MCP 协议端点（`/mcp`），支持 agent 客户端完成连接、获取工具清单、调用工具的完整链路。接入采用 OAuth 用户凭证（resource server 模式）：MCP 客户端经授权服务器发现 → 浏览器授权码 + PKCE 登录授权 → 凭证交换完成接入，访问凭证代表完成授权的 Herald 用户；仅填写服务地址即可连接，无需创建凭证。提供管理面五项 + self 面四项共九项只读查询能力，严格按租户隔离。`/mcp` 不消费 Client API Key 体系，与 API Key 角色管理（`docs/prd/integration/api-key-roles.md`）无依赖；该体系自身语义不变。

范围外：写操作工具（创建用户、发放积分、修改配置等；扩展时按逐工具安全评审准入）；开放式动态客户端注册（任意调用方可注册并获得独立客户端凭据）与 RFC 7592 客户端管理（仅保留返回预置客户端身份的受控 pass-through 注册端点，无注册状态、无独立凭据、无管理协议）；Client API Key 接入 `/mcp`（`/mcp` 仅接受 OAuth 用户凭证；Herald 其余外部 API 的 API Key 能力面不受影响）；token JWT 化与 JWKS 验证路径（访问凭证维持不透明形态、服务端本地验证）；新增用户主动授权确认页（沿用既有 OAuth consent 分支授权模型，复用既有登录页与授权同意页）；外部 MCP server 授权服务器（由 `docs/prd/integration/mcp-server-auth.md` 承载）；管理后台新增独立管理页面（内置 MCP 客户端仅呈现于既有 Client App 列表）；新增 RBAC 权限定义或内置角色（管理面复用既有权限体系）；专用独立部署形态（MCP 端点与现有服务同进程暴露）。

前提依赖（均为既有能力，零新增外部依赖）：授权码 + PKCE 授权服务器（授权、凭证交换、state 与授权码一次性、redirect 白名单校验）；浏览器 token 家族生命周期（轮换刷新、复用检测吊销、绝对上限）与共享 Bearer 验证中间件（含 client_app 与用户状态复核）；用户主体 RBAC 与 realm 隔离校验；Client App 实体、内置应用保护与禁用级联规则（`docs/prd/integration/client-app.md`）；既有登录页与登录同意闸门；服务限流与安全中间件栈；官方文档站与面向 agent 的文档索引。

## 业务规则与状态

### 工具面

- 管理面五项只读查询：查询用户（列表与详情）、查询指定用户的积分余额、查询指定用户的积分交易流水、查询本租户审计日志、查询本租户配置状态概览。
- self 面四项只读查询：我的资料、我的积分余额、我的积分交易流水、我的订阅与权益状态——操作对象一律从授权身份推导。
- 不提供任何修改、删除或创建类工具；写操作进入前必须逐工具通过安全评审，评审要素含最小权限映射、审计覆盖、排除不可逆/破坏性操作、批量上限、限流约束与返回字段最小化。

### 鉴权与授权

- `/mcp` 仅接受 Herald 自身签发、audience 绑定 MCP 资源的 OAuth 用户凭证；Client API Key 的两种传输形态（专用请求头与按 API Key 解释的 Bearer）一律拒绝，不进入鉴权路径。凭证缺失或无效时返回规范要求的授权挑战与授权服务器发现入口（RFC 9728 受保护资源元数据），MCP 客户端据此引导用户完成浏览器授权。
- 授权流程：MCP 客户端经授权服务器发现发起授权码 + PKCE（S256）流程；授权请求显式携带 MCP 资源标识（RFC 8707 resource indicator）并端到端绑定到签发凭证；用户在既有登录页完成认证（含登录同意闸门），授权批准按既有 RFC 6749 consent 流程——无授权记忆时登录后不直接发码，统一回跳既有授权同意页由用户批准/拒绝；有授权记忆时静默批准；state 与授权码一次性使用。
- 客户端资格：自有 MCP 资源的授权资格除预置客户端与手工注册 Client App 外，同样向经客户端元数据文档自证的公共客户端开放（统一客户端资格规则见 `docs/prd/integration/mcp-server-auth.md`「业务规则与状态」）；预置客户端零配置接入链路与九项工具能力不变。
- 预置客户端身份经受控 pass-through 动态注册端点取得：授权服务器元数据声明注册端点，该端点在通过校验（限流 + 规范请求 + loopback 回调形状）后返回预置客户端身份，不创建任何注册状态；兼容以动态注册为接入前提的主流客户端。
- audience 隔离：签发凭证内嵌 audience 并在 `/mcp` 验证时强匹配；既有浏览器会话凭证（未携带 MCP 资源标识）不得访问 `/mcp`，MCP 凭证亦不得访问管理台/用户中心凭证面——两个凭证面双向不通用。
- 凭证生命周期：沿用既有 token 家族模型（轮换、复用检测吊销、绝对上限），对客户端保持不透明；支持标准刷新授权类型，长会话可续期；授权用户被禁用或强制下线、内置 MCP 客户端被禁用时，名下 MCP 凭证即时失效。

### 权限与数据

- 权限规则（管理面）：每项管理面工具同时受 `mcp:admin:read` scope 与授权用户既有查看权限（用户查看、积分查看、审计查看、设置查看）双重门控；未持 `mcp:admin:read` scope 时按 scope 不足返回授权挑战引导重新授权，未持对应 RBAC 权限时拒绝读取并告知需由管理员授予对应角色权限，扩大 self scope 不能取得管理权限。
- self 面规则：self 工具不接受指定其他用户；对应读能力的 MCP scope 是唯一能力许可门控，任何 Herald 用户持有所需 scope 即可读取本人数据，无需管理员授予查询角色；scope 不足时拒绝读取并提供客户端可识别的授权挑战与重新授权所需范围。MCP 专用授权 scope 集：self 面读能力的许可范围门控，加上管理面只读范围 `mcp:admin:read`（管理面工具仍需同时满足 RBAC 权限）；不含任何写权限。
- 租户边界：所有工具仅能访问授权用户所属租户的数据；查询目标不在所属租户时表现为资源不存在，不返回任何数据。
- 校验顺序：鉴权（含 audience 匹配）、权限/scope、取数三道校验按序执行——先鉴权、再权限、后取数。
- 积分余额口径：管理面返回指定用户在 Realm 范围内的余额；self 面返回授权用户本人的余额。
- 时间筛选格式：积分交易与审计工具统一接受 RFC 3339 时间戳，或按 UTC 零点解释的 `YYYY-MM-DD`。
- 数据最小化：工具返回字段以回答业务问题所需为限，不透出多余字段，降低查询结果被 agent 带出至第三方模型的数据面。
- MCP 专用限流：每个授权用户的 MCP 请求量受独立的限流约束，超限明确拒绝；限流与具体工具的业务权限检查互相独立。
- 用量与观测：只读阶段不新增审计事件；服务级可观测手段沿用。

### 内置 MCP 客户端

- 每个 Realm 预置一个内置 MCP 公共客户端（PKCE-only），默认停用——agent 接入为 opt-in，租户管理员须在 Client App 列表显式开启（播种与默认启停的内置客户端基线见 `docs/prd/core/realm.md`「业务规则与状态」）。
- 回调仅允许已登记的 loopback 地址：支持 IPv4/IPv6 loopback IP 与客户端兼容所需的 localhost，允许动态端口，但回调协议、主机及路径仍须匹配登记值，不允许任意路径或非 loopback 地址；loopback 回调可使用 HTTP，其余授权通信使用 HTTPS。
- 属系统内置、不可删除；禁用即吊销名下全部 MCP 凭证并拒绝新授权，构成本 Realm 关闭 MCP 接入的开关；重新启用不恢复既有授权，agent 须重新完成浏览器授权。

### 关键状态与异常

- 接入异常：未完成授权、凭证无效或已被吊销（token 家族吊销、授权用户被禁用/强制下线、内置 MCP 客户端被禁用）均在连接/调用入口以授权挑战拒绝，agent 客户端引导用户（重新）完成浏览器授权。
- 调用异常：权限不足或 scope 不足、资源不存在（含跨租户目标）、参数校验失败均返回 agent 可读错误，不返回部分数据；未找到、参数错误以工具级错误返回。
- 管理面 RBAC 不足明确指引角色授权，不诱导重复登录；self scope 不足通过授权协议错误与挑战指引重新授权，不能仅返回工具文案；所有拒绝均不返回查询数据，不向 agent 暴露内部错误细节。
- audience 错配：浏览器会话凭证访问 `/mcp`、MCP 凭证访问其他凭证面，均被拒绝——凭证面之间不互通。
- 观察期与去留条件：上线后设 4-6 周观察期；若无 agent 使用信号、无社区反馈增长，则停止扩展写操作，降级为实验特性或下线。认证与工具面的后续修订不重置该观察期、不撤销去留条件。

## 功能与验收

- 主流 MCP 客户端满足仅填写服务地址的接入目标，无需创建凭证或手工补填客户端身份：经浏览器授权完成连接，并列出全部九项查询能力（前提：租户管理员已在 Client App 列表开启默认停用的内置 MCP 客户端）。
- 接入验收以真实客户端全链路实测为准：使用真实 MCP 客户端（至少 Claude Code 与 VS Code）的全新配置，在管理员开启内置 MCP 客户端后仅填写对应租户的 MCP 服务地址，自动取得预注册客户端身份，经浏览器授权后发现并调用查询能力，并记录客户端版本、配置、预注册信息取得方式和实际回调地址；需要手工补填客户端身份、未获准回调或无法完成授权均不满足零配置验收。
- 管理面工具按授权用户的 RBAC 正确放行与拒绝：持对应权限的用户调用每项工具均返回正确的租户数据；未持权限时明确拒绝并指引角色授权，不受 self scope 变更影响。
- self 面工具返回授权用户本人的资料、积分余额、流水与订阅，且不接受指定其他用户；无管理权限的普通用户持有所需 scope 即可成功查询，scope 不足时拒绝并通过授权挑战引导补足范围。
- audience 隔离双向生效：浏览器会话凭证不能访问 `/mcp`，MCP 凭证不能访问管理台/用户中心凭证面。
- Client API Key 的两种传输形态在 `/mcp` 均被拒绝；接入文档、场景测试与示例均为 OAuth 路线。
- 长会话经标准刷新授权类型续期不断线；凭证吊销（用户禁用/强制下线、内置客户端禁用）即时生效。
- 内置 MCP 客户端在管理台 Client App 列表可见并标注系统内置、不可删除（与既有内置应用保护一致）；停用交互为直接切换启停开关、无确认对话框，开关旁呈现行内提示（停用会关闭已有与新增授权；重新启用后旧授权不可恢复，agent 需重新授权）；内置 MCP 客户端的编辑页为受保护形态（仅呈现说明与启停语义，不挂载通用编辑表单）。
- 浏览器授权体验由 MCP 客户端拉起浏览器完成，复用既有登录页、登录同意闸门与授权同意页，无新增页面；agent 客户端内的工具交互由 agent 客户端自身呈现，Herald 不控制其 UI。
- Live Demo 环境端到端可用：真实 agent 客户端完成 OAuth 接入并成功执行查询。
- 官方接入文档与文档站 MCP 集成指南为 OAuth 路线（含各客户端配置示例、浏览器授权说明与连通性自检）；面向开发者的可见面为接入文档与连通性自检说明。
- 按观察期与去留条件评估产品使用信号。

## API 相关约束

- 能力范围：仅查询类工具能力（九项）；授权能力面含受保护资源元数据发现（RFC 9728）、授权码 + PKCE 签发（resource 参数扩展）、标准刷新授权类型、受控 pass-through 客户端注册端点（RFC 7591 形状，返回预置身份）；无写入、回调或推送类能力。
- 访问控制：OAuth 用户凭证（audience 绑定 MCP）+ 管理面既有权限检查 / self 面 MCP scope 门控 + 租户隔离（校验顺序见「业务规则与状态」）。
- 授权服务器关系与例外范围：以 `docs/prd/auth/oauth.md` 为基线，MCP 侧补充 resource/audience 绑定、标准刷新授权类型、授权服务器元数据与受保护资源发现；另对内置 MCP 公共客户端解释 self 读 scope，并允许 loopback HTTP 动态端口回调。这些例外仅适用于该客户端及 MCP 授权；其他客户端的非 openid scope 透传与端口精确匹配规则继续按发布基线执行（redirect_uri 的 scheme 校验不区分环境，见 `docs/prd/auth/oauth.md`「业务规则与状态」）。
- 协议边界：实现 MCP 现行稳定规范（2026-07-28）的 OAuth 分支要求（受保护资源元数据发现、loopback 回调、PKCE）；MCP 端点是独立于既有 REST 管理 API 的协议面，不进入 REST 接口文档（OpenAPI）体系；协议版本兼容性与具体端点形态、工具命名、入参结构、scope 命名不在本 PRD 定义，归技术设计阶段。
- 兼容性：`/mcp` 不接受 Client API Key；其余外部 API 的 API Key 能力面（`docs/prd/integration/api-key-roles.md`）语义不受影响。

## 参考资料

- 用户故事：US-MCP-001～011（`docs/user-stories/integration/mcp-server.md`）
- 相关 PRD：`docs/prd/auth/oauth.md`（授权服务器基线与授权模型）、`docs/prd/auth/openid-connect.md`（well-known 元数据端点先例）、`docs/prd/integration/client-app.md`（内置应用保护与禁用级联）、`docs/prd/auth/permissions.md`（RBAC）、`docs/prd/integration/api-key-roles.md`（API Key 面，不受本功能影响）、`docs/prd/billing/points.md`（积分系统）、`docs/prd/core/audit.md`（审计日志）、`docs/prd/integration/mcp-server-auth.md`（外部 MCP server 授权服务器，外延本 PRD 授权侧）
- 官方 MCP 集成指南：https://www.fornetcode.com/en/docs/integration/mcp（中文：https://www.fornetcode.com/zh/docs/integration/mcp）
- MCP Authorization Specification（2026-07-28）：https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization
- RFC 9728（Protected Resource Metadata）、RFC 8707（Resource Indicators）、RFC 8252（Loopback Redirect）
