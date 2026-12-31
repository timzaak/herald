# App Store / Google Play 内购（IAP）支持

## 概述与范围

移动端 App 受 Apple/Google 数字商品政策约束，无法使用 Stripe/Creem，必须走平台内购。IAP 是与 Stripe、Creem 并列的独立支付渠道，不是钱包（Apple Pay / Google Pay 由钱包支付 PRD 承载）。Apple App Store（StoreKit 2）与 Google Play Billing 双平台同期接入，履约以客户端凭证提交为权威触发源。核心能力：

- **IAP 凭证配置**：Realm Admin 在支付平台管理页配置 Apple（Bundle ID / Apple App ID（数字；production 环境必填——Apple 验证库政策要求，sandbox 不使用；未配置时凭证校验失败关闭，须在管理表单补配后方可恢复验证）/ Issuer ID / Key ID / `.p8` 私钥 / 通知环境 sandbox 或 production）与 Google（Package Name / Service Account JSON）的服务端校验凭证；Apple 侧另含服务端通知接收配置
- **IAP 商品 → entitlement 映射**：复用现有映射模型，provider 取 IAP 类型，external_product_id 取商店商品 ID；编目覆盖订阅（recurring）与消耗型积分包（one_time）两种商品类型；非消耗型买断与非续期订阅的产品规则由 `docs/prd/billing/pay_model.md` 承载（IAP 侧凭证提交、通知、轮询行为一致）
- **客户端凭证提交驱动履约（主路径）**：移动 App 通过既有 api-billing 浏览器路由提交 Apple `jwsRepresentation`（JWS 密码学证明）或 Google `purchaseToken`，Herald 校验后履约，作为购买履约的权威触发源
- **Apple 服务端通知兑付（事件流 + 兜底）**：接收 Apple App Store Server Notifications V2，驱动续费、退款、取消等后续生命周期，并对漏发的购买事件兜底
- **Google 生命周期定时轮询（无 RTDN）**：定时任务对活跃 Google 订阅逐 token 回查 Developer API 并拉取作废/退款记录，驱动 Google 续费、退款、取消等生命周期，事件延迟以对账间隔为界
- **IAP 权益查询**：第三方应用通过既有 SDK / api-billing 路由查询 IAP 订阅状态与 entitlement_key，与 Stripe / Creem 订阅统一格式返回
- **定时拉取对账（IAP 适配）**：定时向 App Store Server API / Google Play Developer API 拉取近期交易与订阅状态；对 Apple 识别并补偿本地缺失的履约事件，对 Google 驱动全部生命周期事件

范围外：Apple Pay / Google Pay 钱包支付（由 `docs/prd/billing/support-googlepay-applepay.md` 承载，互不依赖）；Herald 移动 SDK（StoreKit 2 / Google Play Billing 的客户端集成、商品展示、购买 UI 与购买失败反馈由各移动 App 集成方自行实现）；IAP 商品定价与商店管理 UI（商品定价、订阅周期、退款规则、佣金档位由各 Realm 在 App Store Connect / Google Play Console 自行配置，Herald 不维护本地商品目录）；Apple/Google 佣金（15–30%）核算（与促销 / 税务边界一致，不在本地实现佣金分摊或定价建议）；IAP 发票 / 税务（Apple/Google 作为 merchant-of-record 对终端用户承担发票与税务义务，Herald 既不为 IAP 交易创建 manual 发票也不同步外部发票，IAP 交易不进入 Herald 发票体系，与 Creem MoR 约束同性质）；跨平台订阅共享（universal entitlement；用户在 App Store 与 Google Play 各自独立订阅）；家庭共享、优惠代码、引导价等商店侧能力（由商店侧承载，Herald 只接收通知并履约）；Google Play RTDN（实时开发者通知）——RTDN 只能经 GCP Cloud Pub/Sub 投递，为避免 GCP 运维负担不接入，Google 生命周期由定时轮询驱动，后续可增量接入且业务语义不变。

前提依赖：既有 Billing 体系（订阅计费与 webhook 补偿模型见 `docs/prd/billing/subscription.md`、统一支付尝试与履约见 `docs/user-stories/billing/payment-attempt.md`、积分系统见 `docs/prd/billing/points.md`）；既有 Entitlement 映射模型（IAP mapping 直接复用其语义，provider 字段取 IAP 类型）；既有自建用户 UI 集成模式（移动 App 经 api-billing 浏览器路由 + Bearer token + scope 接入，`docs/user-stories/integration/custom-user-ui.md`）；集成方自有 Apple Developer / Google Play 账号（IAP 商品创建、商店发布、平台凭据由集成方负责，Herald 只持有服务端校验与通知接收所需凭证）；Apple Root CA 信任锚（Herald 自管 Apple Root CA 证书，作为 JWS 验签信任根，不依赖第三方）。

## 业务规则与状态

### 配置管理规则

- 每个 Realm 使用独立的 App Store / Google Play IAP 凭证配置，复用通用 realm_config 与管理端配置 UI，与 Stripe/Creem 配置入口一致
- 私钥、Service Account JSON 等敏感凭证以明文存储并以 `is_secret` 标记（响应脱敏、不回显），应用层加密为后续统一工作（与现有 provider 凭据存储口径一致）；编辑时留空则保留旧值
- 仅持 `settings.manage` 的管理员可修改配置；查看需 `settings.view`（与 WeChat/Stripe 等现有 provider 的通用 Realm Config 权限面一致）
- 删除 IAP 凭证前需检查是否有活跃订阅，存在活跃订阅时拒绝删除并提示数量

### IAP 商品映射规则

- 映射承载于现有 provider-agnostic 映射模型，provider 取 IAP 类型（Apple App Store IAP / Google Play Billing），external_product_id 取商店商品 ID
- 商品定价、订阅周期、退款规则、佣金档位由 Apple/Google 作为事实来源；Herald 不维护本地商品目录
- 同一 provider + 商品 ID 在同一 Realm 内唯一，重复创建被拒绝
- 映射必须标注商品类型（订阅 / 消耗型积分包），履约路径由商品类型决定
- 禁用映射后，匹配该商品的通知仍更新订阅投影，但不触发积分发放或权益授予；重新启用后恢复
- Apple / Google 均不提供商户商品目录同步 API（无 Stripe/Creem 等价能力），external_product_id 与积分/权益策略由 Realm Admin 手工配置，不存在「同步失败」路径

### 客户端凭证提交规则（履约主路径）

- 移动 App 通过既有 api-billing 浏览器路由（Bearer token + `PurchaseInitiate` / `PurchaseStatusRead` scope）提交 Apple `jwsRepresentation` 或 Google `purchaseToken`
- Apple：Herald 用自管的 Apple Root CA 信任锚对 JWS 做 x5c 证书链 + ES256 签名本地验签（密码学证明，无需回调 Apple），验签失败拒绝履约
- Google：Herald 调 Google Play Developer API 回查真实状态，以 API 返回状态为准
- 客户端提交不被信任，必须经上述密码学或 API 校验后才予履约
- 凭证校验失败或归属不符当前用户时拒绝履约，返回明确失败原因；凭证校验先于支付尝试创建，校验失败不产生支付尝试记录，由客户端修正后重新提交。履约失败（付款已成功）的支付尝试立即回滚为 Failed（满足下文死区恢复前置条件，客户端重提交可补救）；确因中断未获终局判定的支付尝试保持待处理，2 小时未完结由过期任务标记过期
- 用户绑定：支付尝试创建时建立 Herald 用户与凭证的关联；IAP 凭证本身可能不携带 Herald 用户标识

### Apple 服务端通知处理规则（事件流 + 兜底）

- 通知必须通过 JWS 签名验证（x5c 证书链 + Apple Root CA 信任锚），校验失败拒绝处理并记录诊断
- 通知以商品 ID 解析本地映射；通知到达次序可能乱序，履约必须幂等
- 商品 ID 在本 Realm 无启用映射时 fail loud，记录诊断并跳过履约，不静默降级
- sandbox 与 production 通知的区分以解码 payload 内的 `environment` 字段为准，不以接收 URL 区分；sandbox 通知可能丢失或乱序，须由定时拉取兜底

### Google 生命周期轮询规则（无 RTDN）

- 定时对全部活跃 Google IAP 订阅逐 token 回查 Developer API 刷新真实状态，以 API 返回状态为准驱动状态机
- 定时拉取作废/退款记录，发现退款/作废并驱动回收
- 轮询间隔必须小于平台事件保留窗口并满足业务时效要求；分页与限流，不触发平台配额
- 轮询发现的变更与客户端提交路径幂等一致，重复轮询不重复副作用

### 履约幂等规则

- 以 Apple `originalTransactionId` / Google `purchaseToken` 为去重键；客户端提交与平台通知两条路径各履约一次、最终一致，重复通知或重复提交不重复发放
- 去重采用「先插入、唯一约束裁决」的收件箱模式：收据提交与 Apple 通知路径都在履约前插入支付事件记录（带在途租约），并发重复投递由唯一约束裁决为恰好一次履约，败者按幂等语义跳过（通知路径记录 IAP 事件类型，恢复由重投/收据重提交驱动，不进重试扫描）；复用既有支付事件幂等约束（外部 ID = IAP 交易标识）

### 确认（acknowledge）截止规则

- Google 订阅与一次性商品必须在购买后 3 天内 acknowledge（订阅）/ consume（消耗型），否则 Google 静默退款；ack/consume 在权益提交事务前执行（ack-first）：若履约成功后才发现 ack 失败，已无重试机会，3 天后 Google 静默退款而用户已获得权益，造成不可挽回的单边损失；反向顺序的 consume 成功而履约失败，可通过死区恢复路径补救
- **consume 后履约失败的死区恢复**：履约失败时不写支付事件幂等记录；客户端重提交同一 purchase token 时，Google 回查显示已消耗。若 Herald 存在同一支付引用的 Failed 支付尝试（即「本系统已 consume 但履约失败」），跳过重复 consume 并重跑履约；无先前尝试或先前尝试非 Failed 时返回明确错误，拒绝渠道外消费的重复履约
- Apple 无对应硬截止，但 StoreKit 2 交易应由客户端 finish

### 履约分发规则（按商品类型）

- 订阅（recurring）：复用现有订阅状态机；收到 SUBSCRIBED / RENEWED / CANCELED / EXPIRED / GRACE_PERIOD / REFUND（Apple 通知）或轮询得到的 API 状态变化（Google）后更新订阅状态，按现有积分策略发放或回收积分
- 消耗型积分包（one_time）：购买成功后发放充值积分，不创建订阅记录，复用现有 one_time 履约
- 退款或过期后权益按订阅状态机降级，历史保留在订阅变更历史

### 安全约束

- 私钥、Service Account JSON 等敏感凭证不得暴露给前端
- 客户端提交的凭证不被信任，必须经 Herald 密码学验签（Apple）或 Developer API 回查（Google）校验真实性与归属后才予履约
- 所有 IAP 操作必须通过 HTTPS；所有 IAP 操作必须记录审计日志

### 数据隔离规则（复用既有）

- 不同 Realm 的 IAP 凭证、支付数据、订阅与权益完全隔离
- Regular User 只能看到自己的订阅与购买记录；Realm Admin 只能查看与操作本 Realm 的配置与数据

### 发票 / 税务边界（复用既有 MoR 约束）

- Apple/Google 作为 merchant-of-record 对终端用户承担发票与税务义务，与 Creem MoR 约束同性质（见 `docs/prd/billing/invoice.md`）
- IAP 交易不进入 Herald 发票体系：Herald 既不为 IAP 交易创建 manual 发票（`invoice_policy` 不影响该约束），也不同步外部发票（Apple/Google 不向第三方提供发票/税务同步 API）
- IAP 交易记录（订阅 / 支付尝试）仍可查询，但不触发任何发票创建或归属逻辑

### 定时拉取对账规则（IAP 适配）

- 定时按 Realm 调用 App Store Server API / Google Play Developer API 拉取近期交易与订阅状态，识别本地缺失或滞后的履约事件
- 对 Google，该拉取同时承担生命周期主驱动（见上文轮询规则）；对 Apple，承担通知补偿，分两层：先拉取投递失败的通知历史做补偿；再对本地仍存活的订阅做全量状态比对，发现 Apple 侧已过期/已撤销的漂移时按交易定向拉取该交易的全部通知历史，复用通知处理管道回放、覆盖「已投递但本地处理失败」的通知；漂移在通知历史中无可回放事件时仅记诊断，不自动改写订阅状态
- 拉取到的事件复用与正常服务端通知相同的领域处理与数据库幂等约束，不重复改变订阅或积分
- 单个 Realm、交易或平台 API 失败不阻塞其他对象；运行统计分别记录 Apple 拉取/状态轮询/漂移发现/回放/失败与 Google token 轮询/作废拉取/回放/失败；不维护独立的笼统「缺失数」：可恢复的缺失以回放计数，只有状态漂移但找不到可回放事件时以漂移发现与上下文诊断体现
- 对账间隔必须小于平台事件保留窗口；拉取支持分页与限流控制，不触发平台限流（间隔为运行参数，可调）
- 状态不一致但不存在缺失事件时只记录诊断，不自动改写数据；不提供手动触发、管理页面或报警通知

### 订阅状态与异常

- 订阅状态（复用既有，非 IAP 新增）：Active / Past Due / Canceled / Expired / Grace Period 等；语义见 `docs/prd/billing/subscription.md`「业务规则与状态」与 IAP 平台通知映射
- 客户端凭证校验失败或归属不符：拒绝履约并返回明确失败原因（凭证无效 / 归属不符 / 已消耗）；校验先于支付尝试创建，失败时不产生支付尝试记录，由客户端修正后重新提交；履约失败的支付尝试立即回滚为 Failed（死区恢复可补救），中断未决的保持待处理、2 小时未完结标记过期
- 通知签名或来源校验失败：拒绝处理，记录诊断，不改变任何权益或积分
- 商品 ID 无对应映射：fail loud，记录诊断并跳过履约，不静默降级
- 客户端提交与平台通知次序错乱：幂等约束（以原始交易标识 / purchase token 为去重键）保证两者各履约一次、最终一致，不重复发放
- Apple 通知丢失、延迟或乱序（尤其 sandbox）：sandbox 通知丢失/乱序是常态；客户端提交为主路径保证购买即时履约，定时拉取在下一周期兜底漏发的后续事件
- Google 轮询间隔内事件延迟：无 RTDN，续费/退款/取消最迟在下一个拉取周期反映到本地；间隔须小于平台事件保留窗口
- Google 3 天 acknowledge 截止：订阅未 acknowledge 或消耗型未 consume 时 Google 静默退款；ack/consume 先于履约执行（取舍见上文确认截止规则），consume 成功而履约失败时经死区恢复路径补救
- 同一用户跨 App Store / Google Play 各有订阅：视为两条独立订阅，不合并、不共享

## 功能与验收

- Realm Admin 可为 Apple App Store IAP 与 Google Play Billing 分别创建、查看、更新、删除凭证配置，敏感字段脱敏、删除受活跃订阅保护
- Realm Admin 可建立 IAP 商品到 entitlement 的映射，覆盖订阅、消耗型积分包两种类型
- 用户在移动 App 完成 IAP 购买后，移动 App 提交凭证，Herald 经密码学验签或 Developer API 回查校验后完成履约，订阅 / 积分按商品类型正确授予
- Apple 服务端通知与 Google 定时轮询分别驱动续费、退款、取消等后续生命周期，且与客户端提交路径幂等一致、不重复发放
- Google 订阅 acknowledge / 消耗型 consume 在 3 天内完成，不触发 Google 静默退款；consume 成功而履约失败时，重提交经死区恢复完成履约，不产生「已付款但永久无法获得权益」
- 商品 ID 无映射时 fail loud 并记录诊断，不静默降级
- 通知签名 / 来源 / 凭证校验失败时拒绝处理，不改变权益或积分
- IAP 订阅状态、退款、过期经 Apple 通知 / Google 轮询正确投影，与 Stripe / Creem 订阅以统一格式查询返回
- 缺失的 Apple 通知与 Google 状态变更能在下一拉取周期被处理，结果与正常路径一致且不产生重复副作用
- 全栈不引入 Herald 移动 SDK；rustls / 去 openssl 路线不被破坏
- 不同 Realm 的 IAP 配置与履约按各自凭证独立生效，互不影响
- 所有 IAP 操作记录审计日志
- 管理入口：支付平台配置管理页面管理 IAP 凭证（与 Stripe / Creem 入口一致）；Entitlement 映射管理页 provider 选项含 IAP 类型；关键操作路径覆盖凭证创建 / 编辑（敏感字段脱敏 + 留空保留）/ 删除（活跃订阅保护）与商品映射创建（选 provider = IAP、填商品 ID、选商品类型、配权益策略）
- 状态反馈：Apple 配置成功后提示需在 App Store Connect 设置服务端通知 URL；Google 配置成功后提示需在 Play Console → API Access 关联 Service Account（无需配置 RTDN）；同步失败以部分完成 + 错误列表呈现，不静默降级
- 终端用户购买路径在移动 App 内完成，Herald 站内不渲染购买 UI；IAP 购买金额由商店决定，佣金不在 Herald 展示；积分 / 权益变化沿用既有不可逆风险提示

## API 相关约束

- 能力范围：IAP 在凭证配置、商品映射、服务端通知接收、客户端凭证提交、权益查询与定时拉取对账上复用既有能力骨架，新增的 IAP 专属能力集中在 Apple 平台通知接收、凭证校验与定时拉取对账；Herald 不暴露 IAP 专属业务端点给前端，移动 App 通过既有 api-billing 浏览器路由发起支付尝试、提交凭证、查询状态
- 访问控制：遵守 realm 隔离与既有 `PurchaseInitiate` / `PurchaseStatusRead` / `PurchaseRead` scope 鉴权；配置写入需 `settings.manage`，查看需 `settings.view`
- 客户端提交的凭证 / token 不被信任，必须经 Herald 密码学验签（Apple）或调用 Google 服务端 API 校验真实性与归属后才予履约
- 金额与积分变更必须可追溯；履约必须幂等
- Realm 边界：每个 Realm 使用独立的 IAP 凭证，平台通知按 Realm 隔离路由
- 兼容性：与 Apple App Store Server API、Google Play Developer API、积分账本、订阅系统的详细契约下沉到技术设计或接口说明；移动 App 端 StoreKit 2 / Google Play Billing 集成与商店侧发布由各客户端集成方负责

## 参考资料

- 用户故事：US-IAP-001～006（`docs/user-stories/billing/support-iap.md`）；US-PA-001～004（`docs/user-stories/billing/payment-attempt.md`）；US-PV-001～002（`docs/user-stories/billing/payment-provider.md`）；US-CUI-008（`docs/user-stories/integration/custom-user-ui.md`）
- 相关 PRD：`docs/prd/billing/subscription.md`（订阅计费，含支付尝试状态机与 webhook 补偿规则）、`docs/prd/billing/stripe-payment.md`（provider 接入参考基线）、`docs/prd/billing/points.md`（充值积分发放模型）、`docs/prd/billing/invoice.md`（MoR 不出 Herald 发票的约束）、`docs/prd/billing/pay_model.md`（买断与非续期订阅）、`docs/prd/billing/support-googlepay-applepay.md`（钱包支付，互不依赖）
- Entitlement 映射（`docs/user-stories/billing/entitlement-mapping.md`）：多价格映射、webhook 解析链等模型，IAP mapping 直接复用其语义，未单列故事 ID
