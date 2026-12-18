# 订阅计费产品需求文档 (PRD)

**创建时间**: 2025-01-30
**优先级**: P0

---

## 1. 相关用户故事

> 详细故事与验收标准请查看 `docs/user-stories/` 中对应文档。

| US-ID | 标题 | 优先级 | 来源 |
|-------|------|--------|------|
| US-EM-001～006 | Entitlement 映射、同步、Webhook 解析、积分策略与订阅投影 | — | `docs/user-stories/billing/entitlement-mapping.md` |
| US-EM-007～009 | 多价格同步配置、Webhook 解析与指定价格购买 | — | `docs/user-stories/billing/entitlement-mapping.md` |
| US-BL-SYNC-001～004 | Stripe metadata、产品名、价格单位与计费周期同步展示 | — | `docs/user-stories/billing/entitlement-mapping.md` |
| US-WC-001 | 定时检测并补偿缺失的 Webhook 事件 | P0 | `docs/user-stories/billing/webhook-compensation.md` |
| US-WC-002 | 补偿处理保持幂等性 | P0 | `docs/user-stories/billing/webhook-compensation.md` |
| US-PA-005 | 用户自助取消支付尝试 | P1 | `docs/user-stories/billing/payment-attempt.md` |
| US-PA-006 | 管理员查看支付订单对账页 | P1 | `docs/user-stories/billing/payment-attempt.md` |
| US-BI-006 | 查看订阅列表 | P0 | `docs/user-stories/billing/subscription.md` |
| US-BI-007 | 第三方应用查询套餐状态 | P0 | `docs/user-stories/billing/subscription.md` |
| US-BI-008 | 查看订阅变更历史 | P1 | `docs/user-stories/billing/subscription.md` |
| US-BI-009 | 查看自己的订阅变更历史 | P1 | `docs/user-stories/billing/subscription.md` |
| US-RA-008 | 订阅套餐管理（现行口径：Provider 商品同步 + Entitlement 映射配置，不提供本地套餐 CRUD/Client App 套餐分配） | P0 | `docs/user-stories/core/realm-admin.md` |

---

## 2. 范围界定

### 2.1 包含功能

- 支持多种支付平台：Creem（真实支付渠道）、Stripe（详见 `docs/prd/billing/stripe-payment.md`）、WeChat Pay（`docs/prd/billing/wechat-support.md`）、Apple / Google 内购（`docs/prd/billing/support-iap.md`）；支付平台配置管理支持添加、编辑、启用/禁用、删除（API Key、Secret Key、Webhook Secret）
- Provider Entitlement 映射管理（查看、配置积分策略、启用/禁用、触发 Provider 产品同步）
- 支付方商品同步与 provider-sourced cache
- 前端 Entitlement 映射管理页面
- 订阅生命周期与升级/降级变更感知：用户在第三方应用选择套餐 -> 重定向到支付页面 -> 完成支付 -> Webhook 通知 -> 创建订阅记录；升降级编排与按比例计费由支付平台处理，Herald 经 webhook 更新投影与积分
- 查询单个订阅的变更时间线
- 按用户、套餐、时间等维度查询订阅历史（Realm Admin）
- 显示变更类型（创建、升级、降级、取消、续费等）
- 显示变更前后的状态对比
- 前端历史记录页面（全局查询和单订阅详情）
- 权限控制（Realm Admin 可查看所有历史，Regular User 只能查看自己的）
- 支付平台 Webhook 集成与事件处理
- 管理端支付订单对账页（Payment Orders）：按支付尝试逐笔查看其触发的履约结果（见 §4 管理端支付订单对账规则）
- 积分充值与订阅事件联动
- Product→Price 多价格同步、映射、购买与 webhook 解析
- Provider 产品名、价格单位、计费周期与 Stripe metadata 的同步展示

### 2.2 不包含功能 (Out of Scope)

- **订阅自动续费**：由支付平台处理，Herald 不负责
- **套餐的功能（features）和配额（quotas）管理**：采用简化模型，由第三方应用自行管理
- **支付方式管理**：不在首版范围
- **计费统计和报表**：由 [billing-statistics](billing-statistics.md) 承载（管理端支付统计与积分消耗统计，固定 7/30 天窗口）；报表导出与更深度分析仍不在范围
- **通知系统**：邮件/短信通知不在首版范围
- **支付事件历史**：支付事件由支付平台处理，Herald 不负责记录
- **导出历史记录**：属于 P2 功能，暂不实现
- **历史记录审计日志**：可选扩展功能，暂不实现
- **历史记录统计分析**：支付/积分消耗汇总口径由 [billing-statistics](billing-statistics.md) 承接；订阅历史专属分析仍单独规划

**相关边界说明**：
- 退款功能：支付平台处理金额退款，Herald 处理积分回收（详见 `docs/prd/billing/points.md`）
- 订阅管理：订阅变更的积分处理规则见 `docs/prd/billing/points.md`

### 2.3 依赖项

- **Realm 系统** — Billing 功能属于 Realm 级别
- **Client App 系统** — 提供调用身份与权益访问范围，商品目录属于 Realm
- **权限管理系统** — Realm Admin 权限检查
- **支付平台集成** — 当前已集成 Creem（真实支付渠道）、Stripe（`docs/prd/billing/stripe-payment.md`）、WeChat Pay（`docs/prd/billing/wechat-support.md`）与 Apple / Google 内购（`docs/prd/billing/support-iap.md`）

---

## 4. 业务规则与状态

### 4.1 业务规则

**Entitlement 映射规则**：

- 映射按价格粒度分辨：同一产品的多个价格是各自独立、独立可购与可配置的映射行，可共享或分别配置 `entitlement_key`；entitlement_key / 计费类型 / 计费周期 / 积分策略均按价格配置并可跨价格共享
- `entitlement_key` 是 Herald 内部和第三方应用识别订阅权益的稳定业务标识
- `provider_entitlement_mappings` 记录 provider、external_product_id、external_price_id、entitlement_key、billing_type、billing_period 和 provider_product_info
- provider 商品/价格展示信息来自支付方同步缓存，不由 Herald 本地手工维护
- `features` 和 `quotas` 由第三方应用自行管理，Herald 不存储这些信息
- 更新价格以支付方为准；Herald 通过同步刷新 provider_product_info
- 映射不存储 checkout_url：收银台链接由每次购买会话按 provider 动态生成（记在支付尝试上），不存在"更新 URL 立即生效"的映射级字段
- Provider-to-Entitlement 映射是 Herald 本地的 allowlist 和只读缓存，不是本地商业目录
- 映射数据以 Herald 本地配置为准；Stripe Product/Price metadata 可作为导入入口，Creem 需要在 Herald 中配置 entitlement 和积分策略
- 映射承载的信息包括：provider、external_product_id、external_price_id（Creem 不适用）、entitlement_key、积分策略字段、`granted_role_ids`（支付成功后授予的 role，见 [support-paywall.md](support-paywall.md)）、规则集合中的 `quota_windows`（配额窗口策略，保存在 `points_distribution_rules`，不是 Mapping 基表字段）、provider_product_info、synced_at
- 列表端点过滤仅支持 provider 与 enabled（含分页），产品名等筛选由前端在已返回数据上执行
- 禁用映射后，匹配该映射的 webhook 订阅事件仍更新订阅投影，但跳过该映射的全部自动**授予**履约：不触发积分策略发放、不续授支付来源 role（`grant_payment_roles` 同步跳过，支付来源 role 可能因订阅周期结束而过期，见 [support-paywall.md](support-paywall.md) §4.2 的禁用映射例外）。**回收不看启用状态**：立即取消/退款/过期撤销等回收路径照常执行积分回收与支付来源 role 撤销（禁用映射只冻结新发放，不放行已授予权益的留存）；管理员重新启用后恢复积分策略执行与 role 续授
- 映射同步失败不应静默降级为默认策略，应 fail loud 并记录诊断；「fail loud」指单行同步失败可观测（返回 `Partial` 状态 + `partial_errors` 列表），非整体回滚；已成功项仍生效，既有缓存不因单项失败被清空

**编目边界**：商品与价格生命周期由支付平台管理；Herald 不维护本地 Product/Plan，不提供套餐删除、升降级或 Client App 套餐分配能力。Herald 通过 `entitlement_mapping` 配置权益，并通过 webhook 感知支付平台上的订阅变化。Provider Ownership 边界：商业目录（Product、Price、Checkout、Customer billing、Subscription lifecycle、Invoice/payment）由支付方拥有；Herald 的职责边界是 Realm/Client App 隔离、用户绑定、entitlement 投影、Webhook 幂等、积分策略与账本及 SDK 读模型。

**订阅投影规则**：
- Subscription 记录是支付方订阅状态的本地投影，不是 Herald 拥有的订阅，订阅生命周期由 Provider 事件驱动
- 投影保留 realm_id、user_id、entitlement_key、status、period 信息与 provider metadata
- 投影不维护 plan_id、本地 tier、本地自定义 billing_period（计费周期以 provider 同步值为唯一来源，见 Provider 同步规则）

**订阅升降级与取消规则**：
- 升级订阅：升降级编排（含按比例计费）由支付平台处理，Herald 不提供套餐化升降级；webhook 感知升级后立即撤销旧积分发放并执行新映射的升级规则
- 降级订阅：Herald 仅更新订阅映射，不改变当前周期发放，待下次续费事件按新映射执行
- 取消订阅：立即取消或周期末取消（`canceled` / `scheduled_cancel`），由 Provider webhook 事件决定（见 §4.2 用户自助取消）

**Webhook 处理规则**：
- 系统采用 realm 隔离的 webhook 端点架构，每个 realm 使用独立的 webhook URL
- Webhook 签名验证失败时拒绝处理请求
- 支持事件幂等性处理，防止重复处理
- 订阅状态转换需通过合法性验证
- 支持 Creem 的 checkout.completed、subscription.active/trialing/paid/paused/canceled/expired/update/scheduled_cancel、subscription.past_due、dispute.created、refund.created 事件
- 支持 Stripe 的 checkout.session.completed/expired/async_payment_succeeded/async_payment_failed、customer.subscription.created/updated/deleted/paused/resumed、charge.refunded、charge.dispute.created/closed、invoice.payment_succeeded/payment_failed/payment_action_required/created/finalized/paid/voided、payment_intent.succeeded/payment_failed 事件（详见 `docs/prd/billing/stripe-payment.md`）
- Stripe `credit_note.created/updated/voided` 事件同样经本 webhook 链路（含补偿重放）处理，但其能力面——落 Credit Note 记录并联动发票退款总额——由 [invoice.md](invoice.md) §4.2 承载，此处不重复定义

**Webhook 补偿规则**：

- 定时按 Realm 对已配置支付平台执行对账；Stripe 拉取近期 Events，Creem 通过交易与订阅查询推导缺失事件。
- 以外部事件 ID 对比 provider 与本地支付事件记录；缺失事件重放与 webhook 相同的领域处理，已处理事件直接跳过。
- 补偿跳过 HTTP 签名与缓存层检查，复用数据库支付事件记录的幂等约束，不能重复改变订阅或积分。
- 单个 Realm、事件或 provider API 失败不阻塞其他对象；记录拉取数、成功数、失败数及带 Realm/事件上下文的错误；已处理事件与墓碑化事件（见下条）的跳过均计入成功数，当前不维护独立的笼统「缺失数」计数
- **不可处理事件墓碑化**：补偿重放中确定永远无法在本 Realm 成功的事件——缺 herald metadata（REST API 对账拉取的事件天然不带 webhook 上下文）、目标对象 NotFound（已被数据清理）或 Forbidden（多 Realm 共享同一 Provider 账号时属于其他 realm 的事件）——标记为已处理后按成功返回，不在每次清扫中永久失败重试；墓碑化失败（写入出错）时该事件保留未处理状态，下次清扫重试
- 状态不一致但不存在缺失事件时只记录诊断，不自动改写数据；不提供手动触发、管理页面或报警通知。
- 对账间隔必须小于 provider 的事件保留窗口；Stripe 拉取支持分页和限流控制。

**管理端支付订单对账规则（US-PA-006）**：

- Payment Order 是支付尝试（payment attempt）的管理端**只读对账投影**：一笔尝试一行，产品名取自映射的 provider 产品信息（缺失回退 entitlement_key），已退款额为该尝试全部退款之和
- 对账只汇聚**直接归属**于该尝试的记录，绝不从当前产品配置或同一用户的其他购买推断履约状态：退款与发票按尝试直接关联；订阅按「同一用户同一 provider 下，存在以该尝试为来源的订阅发放事件，或发票把该尝试与订阅关联」回连；积分发放（Credit 台账与配额）按以该尝试为来源的分发事件回连；角色按以支付为来源（该尝试或其归属订阅）的用户角色授予回连
- 访问控制：列表与详情要求 `billing.view`；详情的积分发放区块附加 `points.view`、角色区块附加 `roles.view`＋`users.view`，缺权限的分区不返回（分区门控而非整页拒绝）；跨 Realm 或不存在的订单按 404 处理
- 列表按创建时间倒序分页，支持按支付参考号/用户/尝试或用户 ID/退款号精确搜索，按支付平台、状态、是否发生过退款筛选

**Provider Metadata 契约**：
- Stripe Checkout 原生上下文使用 `herald_realm_id`、`herald_user_id` 和 `herald_mapping_id`；Mapping UUID 与 entitlement_key 不可互换
- Payment Attempt 通道使用 `heraldRealmId`、`heraldUserId`、`targetType`、`targetId`、`attemptId`，作为额外 metadata 传递；这套既有键名与 Stripe 前缀键并存
- `herald_billing_kind` 是 webhook 可接受的计费类型提示（`subscription` / `one_time`），当前 Checkout 不保证写入；缺省时从事件和本地 Mapping 推导
- Stripe 分层策略：稳定映射放 Product/Price metadata，请求特定信息（user、attempt）放 Checkout Session/Subscription metadata
- Creem：metadata 写入 checkout 请求，后续 webhook 返回该 metadata
- Checkout 创建从已验证的 Realm、用户和购买目标构造 metadata，不要求调用方手填上述整套键值

**Webhook Entitlement 解析链**：
- Webhook 通过 metadata 提取 herald_entitlement_key 等映射信息
- 解析 fallback 链：webhook metadata 中的 herald_entitlement_key → 本地 mapping（按 provider + external_product_id 查询）→ fail loud
- Webhook 优先按 `herald_entitlement_key` 解析权益，再以实际的 provider + product + price 匹配价格策略；metadata 缺失时直接按该三元组匹配
- 一产品多价格但事件无法唯一确定价格时 fail loud，不使用默认价格或默认积分策略
- 用户绑定由已验证的购买尝试或支付事件中的用户标识确定。商品映射不能确定用户。已有订阅的租户、用户、渠道和外部订阅 ID 不可由普通 webhook 改写，冲突时拒绝履约
- Metadata 缺失 entitlement_key 时尝试本地 Mapping 解析；所有解析路径均失败时 fail loud，记录诊断

**Provider 同步规则**：
- 全量同步：管理员手动触发，调用支付方 API 读取所有 Product/Price 信息并更新 provider-sourced cache；Stripe 可同时导入 metadata
- 增量同步：webhook 事件触发，从 webhook payload 中提取 metadata、外部 ID 和可用产品信息更新订阅投影或缓存
- 同步失败时本地缓存继续服务，但记录失败诊断
- 管理员可查看同步状态（最后同步时间、同步来源、同步结果）
- 对具备 Price 概念的支付方，按价格粒度建立或更新映射；Stripe 完整支持 Product→多 Price，Creem 以 Product 作为单一价格单元
- 支付方提供的名称、描述、金额、币种和计费周期覆盖本地展示缓存，但不得覆盖 Herald 管理的 entitlement、积分和 quota 策略
- Stripe 金额按最小货币单位换算，Creem 按 provider 返回的显示值展示，不跨 provider 共用换算规则
- Stripe Product/Price metadata 随同步写入展示缓存并只读展示；Creem Product 无对应 metadata 时保持为空，不伪造
- Stripe 计费周期以 `Price.recurring.interval` 为唯一来源且只读；Creem 未提供时显示为空，不人工推断
- `billing_period` 与 `quota_windows` 相互独立，不要求相等或整除；同步不读取或校验额度窗口
- 所有同步展示信息（含 metadata）存放于 provider_product_info 结构内，仅作为展示数据，不作为计费或扣点依据（checkout 引用真实 provider 价格）

**购买对象统一**：
- 购买目标统一为 entitlement_mapping，通过 mapping 的 billing_type 决定履约（三分模型口径见 pay_model.md §2.2/§4）
- 用户选择具体价格后发起购买；Stripe checkout 引用真实 Price，不临时重建价格
- billing_type=one_time → 发放 topup_credit，不创建 subscription
- billing_type=non_renewing → 创建固定服务期的订阅记录，到期不自动续费（履约细节以 pay_model.md 为准）
- billing_type=recurring → 创建/更新 subscription，积分由后续 webhook 事件触发

**One-time vs Recurring Webhook 分发规则**：
- Stripe：checkout.session.completed 按 mode 分发
  - mode=payment（one-time）：完成支付尝试，发放 topup_credit
  - mode=subscription（recurring）：走现有 subscription 创建/同步逻辑
- Creem：checkout.completed 按以下优先级解析 billing type 分发（Creem 原生词形如 `onetime`/`subscription` 先规范化为 `one_time`/`recurring`）
  1. 事件 metadata 中的 `herald_billing_kind`
  2. 事件 `object.product.billing_type`（Provider 商品目录报告的词形）
  3. 按 provider product ID 查找本地 mapping 的 billing_type（仅当前两者均缺失时）
  4. 均缺失时默认按 recurring 处理
  - one-time：完成支付尝试，发放 topup_credit
  - recurring：等待 subscription.paid 事件

**One-time 购买规则**：
- 购买成功后发放 topup_credit，不创建 subscription 记录
- 发放数量与有效期由 mapping 的积分分发规则（`points_distribution_rules`，trigger=`topup`）决定；积分策略由规则集合表达（见 multi-wallet-grant-rules.md），无标量积分策略字段
- 用户购买页列出 enabled 且 billing_type=one_time 的 entitlement mappings
- 没有启用的 one-time mapping 时不显示购买入口
- 促销策略由支付平台管理（Stripe Coupons/Promotion Codes、Creem Discount Codes），Herald 不在本地实现促销逻辑
- 购买记录基于支付尝试记录和积分交易记录查询

**积分充值联动规则**：
- 积分充值由 mapping 的积分分发规则（`points_distribution_rules`）按触发器驱动：首次订阅 `subscription_initial`、续费 `subscription_renewal`、升级 `subscription_upgrade`、一次性购买 `topup`（积分策略由规则集合表达，无标量积分策略字段，规则模型见 `docs/prd/billing/multi-wallet-grant-rules.md`）
- 充值操作与数据库事务绑定，使用乐观锁防止并发问题
- 充值失败不影响订阅状态

**数据安全规则**：
- API Secret Key 和 Webhook Secret 以 realm_config 明文存储并以 `is_secret` 标记（响应脱敏、不回显），应用层加密为后续统一工作（若所有 provider 凭据统一加密，Stripe 一并受益）
- 只在创建和更新时显示完整 Secret，查询时只显示部分掩码
- 删除支付平台前需检查是否有活跃订阅

**数据一致性规则**：
- 订阅变更时必须同步创建历史记录
- 历史记录一旦创建不可修改
- 确保变更前后的状态准确性
- 敏感信息（如支付详情）不记录在历史中

**权限规则**：

| 操作 | 需要权限 | 说明 |
|------|---------|------|
| 查看 Entitlement 映射 | `billing.view` | Realm Admin |
| 触发 Provider 同步 | `points.manage` | Realm Admin；同步会创建未配置的 draft mapping（enabled=false，不绑定积分账户，积分分发规则由管理员后续经映射管理端点配置），故门控在 points.manage（domain 层另校验 billing.manage） |
| 更新/禁用映射（single PATCH） | `billing.manage`（写 credit 字段时附加 `points.manage`） | Realm Admin；batch 更新路径同为 `billing.manage` 无条件 + credit 字段附加 `points.manage` |
| 批量更新映射（batch PATCH/PUT） | `billing.manage`（+ credit 字段附加 `points.manage`） | Realm Admin；batch 端点仅承载更新（查看走列表/详情 GET，`billing.view`） |
| 查看订阅投影 | `billing.view` | Realm Admin |
| 订阅取消 | — | 无管理端取消入口；仅用户自助取消（Provider 驱动） |
| 查看订阅变更历史（Realm Admin） | `billing.view` | Realm Admin |
| 查看自己的订阅变更历史 | 认证用户 | Regular User |

### 4.2 关键状态与异常

**订阅状态定义**：

- **Active** — 订阅正常生效中，用户享有完整访问权限
- **Past Due（逾期）** — 收到 `subscription.past_due` 事件触发；立即撤销访问权限；用户更新支付方式后可恢复 Active 状态；多次支付失败后转为 Expired
- **Disputed（争议中）** — 收到 `dispute.created` 事件触发；争议调查期间保持访问权限；记录争议详情（ID、金额、原因）；争议解决后根据结果转为 Active 或 Canceled
- **Scheduled Cancel（预定取消）** — 收到 `subscription.scheduled_cancel` 事件触发；用户在计费周期结束前仍可正常访问；可在周期结束前取消预定取消操作
- **Canceled** — 订阅已取消
- **Expired** — 订阅已过期；过期后自动降级为 Free tier
- **Incomplete（未完成）** — 支付需在 23 小时内完成，期间无访问权限；超时未完成则转为 Expired
- **Trialing（试用中）** — 试用期间享有完整访问权限
- **Paused（暂停）** — 订阅暂停中，无访问权限
- **Pending（待处理）** — 本地扩展状态，用于支付流程中间态

> **退款说明**：`refund.created`（Creem）/ `charge.refunded`（Stripe）事件不作为独立订阅状态。退款事件记录订阅历史事件（`SubscriptionHistoryEvent`，类型 `Refunded`）并触发积分回收（按退款类型比例撤销），不改变订阅状态。详见 `docs/prd/billing/points.md`。

**用户自助取消（Provider-driven self-service cancel）**：

- 用户可在「我的订阅」页主动取消自己的订阅；取消请求由 Herald 转发到对应 Provider 的取消 API，而不是仅做本地状态翻转。
- **Stripe / Creem**：取消请求成功只确认 Provider 已接收；Herald 不根据同步响应直接改写本地订阅投影，最终 `Canceled` / `Scheduled Cancel` 状态及历史事件由后续 webhook 驱动，以避免响应与事件乱序形成双真源。
- **Apple / Google（IAP）订阅**：Herald 不支持用户在应用内直接取消 IAP 订阅，对该渠道的自助取消请求返回明确错误（`400`），引导用户前往 App Store / Google Play 系统设置完成取消；IAP 取消由商店服务端通知驱动后续状态流转。
- Provider webhook 到达后，取消结果（立即或周期末）写入订阅历史事件（`canceled` 或 `scheduled_cancel`）。
- 管理端不提供直接取消订阅的操作：订阅取消统一经用户自助入口（Provider 驱动）；管理员侧保留订阅列表/详情/历史的查看能力。

**订阅变更事件类型**：

| 类型 | 说明 | 触发场景 |
|------|------|---------|
| `created` | 创建订阅 | 用户首次订阅套餐 |
| `upgraded` | 升级套餐 | 从低级套餐升级到高级套餐 |
| `downgraded` | 降级套餐 | 从高级套餐降级到低级套餐 |
| `canceled` | 取消订阅 | 用户主动取消订阅 |
| `expired` | 订阅过期 | 因未续费而过期 |
| `renewed` | 续费订阅 | 成功续费 |
| `reactivated` | 激活订阅 | 已取消的订阅重新激活 |
| `billing_period_changed` | 计费周期变更 | 从月付改为年付或反之 |
| `past_due` | 支付逾期 | 续费支付失败 |
| `disputed` | 争议中 | 客户发起拒付（chargeback） |
| `paused` | 暂停订阅 | 订阅被暂停 |
| `entitlement_changed` | 非定向权益变更 | 订阅继续但映射的 entitlement_key 变化 |
| `scheduled_cancel` | 预定周期末取消 | 取消请求在当前周期末生效（取消前仍有访问权） |
| `refunded` | 退款 | 收到退款事件；记录退款上下文，不改变订阅状态（撤销走取消/过期路径） |

**异常场景**：
- 删除有活跃订阅的支付平台配置：拒绝操作并提示活跃订阅数量
- 禁用有活跃订阅的 Entitlement 映射：单条 PATCH 与批量更新均返回 409；批量更新整批事务回滚（`mapping_in_use`，携带活跃订阅数量）；映射不提供删除操作，下线以禁用承载。守卫的"活跃"口径（`ACCESS_GRANTING_SUBSCRIPTION_STATUSES`）为 active/trialing/past_due/scheduled_cancel/dispute——比 §4.2 的访问权口径宽（`past_due` 无访问权但计入禁用阻断：可经支付方式更新恢复 Active，属可恢复中间态，保守阻断）；provider 配置删除守卫同口径
- Webhook 签名验证失败：拒绝处理请求

---

## 5. 验收目标

- Realm Admin 可同步支付方商品，并按价格查看、配置和启用/禁用 Entitlement 映射
- 同一 Product 的多个 Price 可独立配置或共享 entitlement_key，并按所选价格正确购买和履约
- Realm Admin 可查看 Realm 内所有订阅变更历史，支持多维度筛选
- Regular User 可查看自己的订阅变更历史
- 禁用有活跃订阅的 Entitlement 映射时，系统整批拒绝并给出明确错误提示（409 `mapping_in_use` 与活跃订阅数量）；支付平台配置在有活跃订阅时删除被拒绝
- Webhook 事件处理后订阅状态正确转换
- 订阅事件（首次订阅、续费）正确触发积分充值
- 缺失事件能在下一补偿周期被处理，结果与正常 webhook 到达一致且不会产生重复副作用

---

## 6. 边界与约束

**适用性**: 适用（API 与前端/交互边界合并陈述）

**API / 集成边界:**
- Entitlement mapping 查询、更新、禁用和 provider 产品同步由 Billing Admin API 提供；映射不提供删除，下线以禁用承载
- 订阅查询：订阅状态、`entitlement_key`、支付平台、周期和订阅变更历史
- 订阅归属由 Realm 和用户共同确定。同一用户可以持有多个相同权益的订阅。支付渠道与外部订阅 ID 全局唯一，跨 Realm 复用时拒绝写入。应用覆盖集只影响积分可见性与消费。
- 用户使用 `GET /api/bill/my/subscriptions` 分页查询本人订阅，使用 `GET /api/bill/my/subscriptions/{subscriptionId}` 查看详情，使用 `POST /api/bill/my/subscriptions/{subscriptionId}/cancel` 取消指定订阅。读与取消分别要求对应 token scope，其他用户的订阅返回 404。
- SDK 使用 `GET /api/ext/bill/{realmId}/users/{userId}/subscriptions` 分页查询，再按本地 ID 调用 `GET /api/ext/bill/{realmId}/subscriptions/{subscriptionId}`。要求同 Realm 的管理密钥及 `billing.view`，普通应用绑定密钥返回 403。旧版按应用查询和取消路径下线。列表页码从 1 开始，默认每页 20 条，最多 100 条。
- 统一购买入口在本地支付尝试的对象型 metadata 中记录 `sourceClientAppId`，值由认证上下文覆盖。该字段只用于溯源，不作为授权或订阅定位条件。历史事件中的 app 字段兼容读取，不参与匹配。
- Checkout 发起：显式传递 `mapping_id + payment_provider`，entitlement_key 由所选价格映射解析得出
- 所有接口遵守 realm 隔离原则；读取类操作需要 `billing.view` 权限或认证用户身份，写入类操作权限见 §4.1 权限规则
- 金额与积分变更必须可追溯
- Webhook 处理需支持回调幂等和失败补偿
- 与支付平台、积分账本、订阅系统的详细契约应下沉到技术设计或接口文档

**前端 / 交互边界:**
- 管理后台入口按权限控制：拥有 `billing.view` 的用户可看到 Billing 相关管理入口（Payment Providers、Entitlement Mappings、Payment Orders、Invoices、Subscription History），不因当前 Realm 尚未配置产品或套餐而隐藏入口
- Payment Orders 对账页（Transactions › Payment Orders，`billing.view` 门控）：列表展示产品名、支付平台、金额币种、状态、已退款额与完成时间；详情分区展示退款、发票、归属订阅、积分发放与支付授予角色，积分/角色分区按查看者权限裁剪（见 §4 管理端支付订单对账规则）
- 个人中心的 Subscription 入口按 Realm 能力开通状态显示：当 Realm 下存在已启用的订阅 Plan 时显示；仅存在历史订阅记录但没有已启用 Plan 时不单独作为显示入口依据
- 订阅购买按钮或 checkout 流程的可用性独立于 Subscription 入口：只有当 Plan 已配置启用的支付平台映射，且对应支付平台已在 Realm 中启用时，才允许用户发起购买；否则显示不可购买状态或禁用购买操作
- 用户选择套餐后，展示该套餐支持的支付平台选项；用户选择具体的支付平台后发起 checkout 请求；如果套餐没有可用的支付平台，禁用订阅按钮并显示提示
- Entitlement 映射列表显示 provider、external IDs、entitlement_key、积分策略、同步状态，以产品名作为主标签（缺失时回退到外部产品 ID）
- 订阅历史界面：Realm Admin 可查看全局订阅变更历史，支持按用户、套餐、变更类型、时间范围、订阅状态等维度筛选、分页和排序；用户可在订阅详情中查看该订阅从创建到当前的完整变更时间线；历史记录按时间倒序排列，显示变更类型、操作者、变更详情和前后状态对比
- One-time 购买页面：产品信息（名称、价格、描述）从 mapping 的 provider_product_info 读取，支付平台选择基于 mapping 关联的 provider
- 状态反馈：禁用有活跃订阅的映射时整批回滚并提示活跃订阅数量（409 `mapping_in_use`，携带 `activeSubscriptions` 计数）；禁用支付平台映射时提示："Existing subscriptions will continue to work, new users cannot select this provider"

---

## 7. 已确认决策

- **简化模型**：Herald 不管理权益的功能（features）和配额（quotas），由第三方应用自行管理
- **Entitlement 映射**：采用 provider 商品到 `entitlement_key` 的映射模型，不维护本地 Plan
- **Webhook 隔离**：每个 realm 使用独立的 webhook URL，realm_id 从 URL 路径提取实现多租户隔离
- **Webhook 补偿复用领域处理**：补偿只重放缺失事件，依赖数据库事件记录保证幂等；状态差异不做自动修复；确定不可处理的事件（缺 metadata、目标不存在或属其他 realm）墓碑化为已处理并计入成功数，不做永久失败重试
- **积分策略归属**：Herald 本地 mapping/entitlement policy 是积分策略 source of truth；provider metadata 只作为可选导入来源
- **Entitlement 映射表保留**：保留 provider-to-entitlement 映射作为 allowlist 和积分策略同步缓存，不纯粹依赖 provider metadata 运行时解析
- **Metadata 统一契约**：使用 `herald_*` 前缀统一 metadata key
- **退款边界**：支付平台处理金额退款，Herald 处理积分回收
- **订阅过期降级**：订阅过期后状态变为 expired/canceled；具体权限降级由第三方应用根据 `entitlement_key` 和订阅状态处理
- **billing_type 决定履约路径**：entitlement_mapping 的 billing_type 按 pay_model.md 的三分模型区分履约——one_time（发放 topup_credit，不建订阅）、non_renewing（创建固定服务期订阅，见 pay_model.md）、recurring（创建/更新自动续期订阅）
- **促销策略委托支付平台**：Herald 不在本地实现促销逻辑，由支付平台优惠券/折扣码管理
- **购买历史数据源**：基于支付尝试记录和积分交易记录查询，不依赖本地产品目录

---

## 8. 参考资料

- 相关 PRD：`docs/prd/billing/points.md`
- 相关 PRD：`docs/prd/billing/stripe-payment.md`
- 相关 PRD：`docs/prd/core/realm-settings.md`
- 用户故事来源见 §1 表格
