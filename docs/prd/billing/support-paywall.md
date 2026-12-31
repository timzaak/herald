# 支付驱动权益门控（Paywall）

## 概述与范围

支付驱动权益门控让购买通过 Herald RBAC 角色直接解锁第三方应用功能：entitlement mapping 新增「支付成功后授予哪些 role」配置维度，与计费类型、积分策略正交叠加；支付成功自动授予 role，订阅类事件驱动撤销，第三方应用凭 role 一行判断解锁。核心能力：

- **one-time 纯权益履约**：允许 one_time 映射不配积分（纯权益型），履约时记录支付成功、不报错、不发积分，行为与 recurring 容错对齐
- **role 授予横切维度**：映射可配置支付成功后授予的 role（支持一个映射多个 role，一对多绑定），与 billing_type、积分策略三者正交叠加
- **支付成功自动授权**：支付成功 webhook 触发自动授予映射配置的 role（一次性=永久解锁不设过期；订阅=周期内有效）
- **一次性永久权益一人一次**：仅当「one_time + 授予 role」组合时，购买前检查是否已成功购买或已拥有该 role，防重复与防并发双购
- **订阅类 role 撤销**：复用现有订阅取消/过期/退款 webhook 链路与补偿框架，撤销因支付授予的 role，幂等且最终一致
- 权限来源可追溯：支付授予与 Realm Admin 手工授予并存时，撤销仅移除支付来源，手工授予不受影响

范围外：裂变 billing_type 或新增商品类型/新名词（横切叠加已统一）；一次性购买 role 关联的过期撤销（一次性=永久解锁，不设过期，不引入后台定时任务）；Herald 自建第三方功能目录（features/quotas，维持现有边界）；支付驱动权限授予 Herald 内置管理端权限（dashboard/billing 等，语义不符）；权限撤销的强实时性 SLA（webhook 延迟属固有约束，只定义容忍窗口）；跨 Realm 的权益门控；一次性权益限时（若未来需要，需重新评估决策）。

前提依赖：现有 RBAC 运行时（权限检查与 role→权限映射，不新建权限空间）；现有 entitlement mapping / 支付尝试记录 / 订阅投影底座；现有 webhook 补偿框架（订阅类 role 撤销复用其幂等键与补偿机制）。RBAC 权限管理见 `docs/prd/auth/permissions.md`。

## 业务规则与状态

### 横切叠加规则（核心模型）

| 组合 | 含义 | 重复购买 | role 撤销 |
|---|---|---|---|
| recurring + 积分 + role | 会员订阅（发积分+解锁） | 续费 webhook 续授 | 订阅过期/取消/退款撤 |
| recurring + 无积分 + role | 纯会员墙（只解锁） | 续费 | 订阅过期/取消/退款撤 |
| non_renewing + 可选积分 + role | 固定期限权益（不自动续费） | 受活跃订阅购买约束 | 到期/取消/退款撤销支付来源角色（WeChat 到期例外见下方渠道边界） |
| one_time + 积分 + 无 role | 积分包（现状） | 可重复买 | 不适用 |
| one_time + 无积分 + role | 纯永久权益墙（买断解锁） | 一人一次 | 累计全额退款时回收支付来源角色（部分退款保留） |
| one_time + 积分 + role | 买断礼包（发积分+永久解锁） | 一人一次 | 累计全额退款时回收支付来源角色（部分退款保留） |

- 三维度（billing_type / 积分策略 / role 授予）各自独立，可为空；空 role 授予 = 纯积分/纯支付记录
- 不裂变 billing_type 枚举，不新增商品类型，不引入「积分包 vs 权益包」之类新名词

### 履约一致性规则

- one-time 映射未配置积分分发规则（触发源 topup）时，履约不报错、不发积分、记录支付尝试成功；该行为与 recurring 未配积分时跳过发放的容错一致

### role 授予规则

- role 来自用户在 Herald 自定义的角色/权限（复用现有 RBAC），不新建权限空间、不引入 `entitlement.*` 新权限格式
- 支付成功自动授予映射配置的 role
- 一次性购买（one_time + role）= 永久解锁，role 不设过期；累计退款达原支付金额 100% 时回收该笔支付来源的 role（部分退款保留，见 `docs/prd/billing/refund-clawback.md`），正常取消或到期不触碰买断 role；`validity_days` 只约束积分有效期，不约束 role
- 订阅（recurring + role）= 周期内有效（靠 webhook 撤销 + 补偿框架最终一致，非过期时间自动失效），续费 webhook 续授；用户角色的过期时间字段仅保存支付周期来源信息，权限检查不按该字段过滤

### 重复购买判定规则

- 仅「one_time + 授予 role」组合强制一人一次
- 购买前检查：是否已存在该映射的成功购买记录，或用户已拥有对应 role；命中时拒绝创建支付尝试并提示
- 积分包（one_time + 无 role）保持可重复购买，recurring 续费不受限
- 并发安全：应用层购买前检查为 UX 快路径，数据层对该映射的成功一次性 role 购买有唯一约束兜底，关闭并发双购窗口

### role 撤销规则

- 订阅的取消、过期或退款触发支付来源 role 撤销；一次性购买仅在累计退款达到原支付金额时触发回收（部分退款保留，见 `docs/prd/billing/refund-clawback.md`）
- **渠道边界（WeChat 例外）**：退款/撤销回收依赖支付渠道的退款信号（webhook 回调或对账）。Stripe/Creem/Apple/Google 均有退款信号源；WeChat 渠道不实现退款回调与争议状态（见 `docs/prd/billing/wechat-support.md`），商户侧退款在 Herald 内无任何事件可扫。因此 WeChat 渠道的 one_time + role 映射退款后 role 无法自动回收，属于本 PRD 撤销承诺的已知渠道级例外——WeChat 商户如需退款，须先在 Herald 手工移除支付来源 role 再行退款
- **渠道边界（WeChat non_renewing 到期缺口）**：non_renewing 行的「到期撤销」同样依赖渠道到期信号源。Apple/Google 由商店终端事件与对账承载；WeChat 渠道无任何到期事件源（webhook 仅覆盖支付成功结果，也不为 WeChat 运行订阅到期扫描），因此 WeChat non_renewing 映射到期后订阅保持 active、支付来源 role 不会自动撤销。这与 Apple 非续期订阅的到期缺口同为已接受的渠道级限制（见 `docs/prd/billing/pay_model.md`「业务规则与状态」）：SDK/第三方可凭订阅的截止时间自行判断到期；需要硬撤销的场景应由商户到期后手工移除支付来源 role，或改用具备到期信号源的渠道
- **渠道边界（争议/撤销事件）**：一次性购买的争议、撤销类事件不触发支付来源角色回收（Stripe、Creem 的争议处理均仅覆盖订阅，订阅争议走既有订阅状态流）；部分退款保留的角色不因争议事件失效。「争议事件回收一次性角色」的能力缺口另立方案解决（细化见 `docs/prd/billing/refund-clawback.md`）
- 撤销仅移除「支付授予」来源的 role 关联；Realm Admin 手工授予部分不受影响
- 撤销操作必须幂等（复用既有 webhook 幂等键），撤销时用户已无该 role（如管理员已手工删除）则幂等跳过，不报错
- 一次性永久权益不会因正常取消或到期事件撤销；累计退款达到原支付金额时必须回收支付来源 role
- 撤销可靠性目标：最终一致，容忍窗口为分钟级，绝不永久漏撤；漏撤视为 P0 故障（适用于有退款信号源的渠道，WeChat 渠道例外见上）
- **乱序 webhook**：cancel 后迟到 renewal 时，若本地订阅投影仍为活跃（如周期末取消等待期、取消后重新激活），续费路径须能重新授予 role，保证「订阅仍活则应有 role」；但订阅删除事件为终态——终态之后迟到的续费支付事件按非法状态迁移拒绝，已撤销的 role 不再恢复，Provider 侧已删除的订阅不得经乱序支付事件复活
- **「订阅仍活则应有 role」的例外——禁用映射**：映射被禁用时续费路径整体跳过（不发放积分、不续授支付来源 role），已授予的支付来源 role 可能因周期结束过期而缺失；重新启用映射后恢复续授（见 `docs/prd/billing/subscription.md`「业务规则与状态」）。撤销路径（立即取消/退款/补偿兜底）不受映射禁用影响，照常回收

### 权限来源可追溯规则

- 支付授予与手工授予必须可区分：支付授予（payment-granted）因支付成功自动授予、可被 webhook 撤销；手工授予（manual）由 Realm Admin 授予、不受支付 webhook 影响
- 撤销、审计、查询场景下能识别 role 关联的来源（支付 vs 手工）

### RBAC 边界规则

- Herald 仅作为 entitlement→role→权限 的键值映射管道；不存储、不解释 features/quotas 语义，权限语义由第三方应用定义；与「Herald 不管理 features」边界不冲突

### 权限规则

| 操作 | 需要权限 | 说明 |
|------|---------|------|
| 配置 entitlement mapping 的 role 授予维度 | `billing.manage` | Realm Admin |
| 查看 role 授予配置 | `billing.view` | Realm Admin |
| 支付成功自动授权 / 订阅撤销 | System Actor（webhook 处理） | 非 UI 操作 |
| 第三方应用凭 role 判断解锁 | 既有 RBAC 权限检查 | Third-party App |

## 功能与验收

- one-time 纯权益购买履约不报错、不发积分、记录成功，与 recurring 容错一致
- 任意购买形态（one_time/recurring × 有无积分 × 有无 role）的 entitlement mapping 可配置并保存
- 支付成功后用户自动获得映射配置的 role；一次性为永久，订阅为周期内有效
- 「one_time + role」组合重复购买被阻止（含并发），积分包仍可重复
- 订阅过期/取消/退款，以及一次性购买累计全额退款时，支付来源的 role 被撤销，手工授予不受影响；一次性购买部分退款保留角色（见 `docs/prd/billing/refund-clawback.md`）
- 撤销幂等，重复 webhook 不产生二次错误
- 第三方应用可凭 Herald RBAC 一行判断解锁，无需自建 entitlement 门控
- Herald 全程不存储/解释 features/quotas 语义
- 配置交互：role 授予维度作为独立配置区域，与积分策略区域并列、互不影响；支持多选用户自定义 role；清空 role 授予保留积分策略 = 纯积分包，清空积分保留 role = 纯权益墙，两者皆空 = 仅记录支付
- 购买交互：one_time + role 商品在用户已拥有该 role 或已有成功购买时禁用购买按钮并提示「已拥有该权益」，后端返回结构化的 `already_owned` 错误（含 entitlement key），前端据错误码渲染文案；one_time 积分包保持可重复购买；支付成功后用户无需额外操作即获得 role
- role 授予/撤销为系统自动行为，用户侧体现为功能可用性变化，无需显式提示（除非第三方应用自行展示）
- 权限来源（支付/手工）在用户角色管理界面可查询/区分，便于排查撤销异常

## API 相关约束

- 不新建权限空间；role 授予复用现有 RBAC role/权限模型；entitlement mapping 配置能力扩展「role 授予维度」（与既有积分策略配置同层；创建时可设置，后续修改走批量更新能力）
- 支付成功 webhook 处理链路扩展：支付成功→授 role、订阅取消/过期/退款→撤 role；第三方应用查询/判断复用既有 RBAC 权限检查能力，不新增 entitlement 专用门控接口
- role 授予维度须支持空映射（无 role 绑定时等同纯权益/纯积分包，行为不变）；one-time 一致性行为向后兼容现有积分包商品
- 所有配置/查询接口遵守 realm 隔离；role 授予维度配置写入需 `billing.manage`，读取需 `billing.view`
- 自动授权/撤销由 System Actor（webhook 处理）执行，非用户 UI 操作；权限来源（支付/手工）必须可追溯，撤销时按来源隔离
- **内部履约通道（信任模型）**：除 provider webhook 外，保留一条服务间内部履约通道，可在不经 provider 回调的情况下将既有支付尝试直接置为支付成功并触发同一履约链（积分发放、支付来源 role 授予、订阅投影）。仅部署内持有内部 API 密钥的服务端调用方可使用——密钥缺失或错误即拒绝；因内部密钥全局有效，调用必须显式声明目标 realm 且与支付尝试归属一致方被接受；履约幂等（重复完成被拒绝），完成来源单独标记（internal，区别于 provider webhook）以供审计区分。该通道为演示/测试支付模拟而存在，真实收款的履约仍一律由 provider 回调驱动
- role 撤销链路必须复用既有 webhook 幂等键与补偿框架，不得另起

## 参考资料

- 用户故事：US-PW-001～006（`docs/user-stories/billing/support-paywall.md`）
- 相关 PRD：`docs/prd/billing/refund-clawback.md`（退款回收增量语义与一次性角色回收全额门）、`docs/prd/billing/subscription.md`（订阅计费、Entitlement 映射、Webhook 处理与补偿规则）、`docs/prd/billing/points.md`（积分系统、退款积分回收）、`docs/prd/billing/pay_model.md`（买断与非续期订阅）、`docs/prd/auth/permissions.md`（RBAC 权限管理）
