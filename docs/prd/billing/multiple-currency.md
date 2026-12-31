# 多货币（按货币选择/本地化）

## 概述与范围

多货币建立在 Herald 已支持的「一产品多货币多价格」目录能力之上，为 Stripe 多 Price 产品叠加购买页货币分组展示（显式选择，无默认货币）与第三方货币查询能力。核心能力：

- 按货币解析价格行：购买/默认解析时按（产品/权益 + 计费维度 + 货币）反查启用的 Stripe 多 Price 映射行；货币为过滤维度，非唯一键
- 显式货币选择：购买页展示某权益全部已配置货币，用户显式选择其一后才渲染价格行；无默认货币、无偏好、无回退链
- 购买页分组展示：对 Stripe 多 Price 产品按货币分组、提供货币切换；同货币下多计费周期/类型并存时由用户在货币组内选择
- api-ext 货币暴露：对每个可购权益暴露其支持的货币集合；订阅类与一次性购买类映射均暴露货币，供 SDK/第三方应用做货币切换与按货币解析
- 渠道降级展示：对 provider/store 侧定价渠道（Creem、IAP、WeChat Pay），购买页降级为单一价格展示，不渲染货币切换器

范围外：改用 Stripe 单 Price `currency_options` 范式（货币选择层建立在现有「一映射行一个 Price」目录之上，不读取 `currency_options`、不改同步逻辑）；provider 侧定价渠道的货币解析（Creem 产品级单一价格、IAP 由商店按地区定价、WeChat Pay 由商户在渠道侧定价，均不纳入 Herald 货币解析）；默认/偏好货币（不设 Realm 默认货币、用户偏好货币或任何回退链）；汇率换算 / 自动本地化定价（Herald 不做货币换算；Stripe Adaptive Pricing 属商店侧行为，Herald 只引用真实 Price，见下文已知展示局限）；provider 侧目录同步模型改造（目录能力已就绪，不新增 Product/Price 结构、不改同步）；促销 / 折扣 / 价格实验（沿用「促销委托支付平台」边界）；退款 / 订阅状态的货币相关改造（退款与积分回收沿用既有模型）。

前提依赖：既有 Billing 目录与同步（一价格一映射行与 provider 产品同步是货币解析的数据基线，见 `docs/prd/billing/subscription.md`）；既有统一支付尝试与履约（货币解析只决定「选哪一行映射」，Checkout 构造与履约链路不变，见 `docs/user-stories/billing/payment-attempt.md`）；既有 Stripe / Creem / IAP / WeChat Pay 集成（货币解析仅对 Stripe 多 Price 生效）；权限系统（api-ext 货币查询遵循既有 SDK 访问控制 `billing.view`）。

## 业务规则与状态

### 货币选择规则

- 不存在默认货币：购买页不预选任何货币，用户显式选择后才展示该货币的价格行（单一货币的权益组直接展示，是唯一选项而非默认；多货币时显示「请选择货币」提示直到选定）
- 货币码比较不区分 ASCII 大小写；对外暴露的货币集合、解析结果统一以大写 ISO 4217 码表达
- 购买页与 api-ext 镜像端点按存储原样返回货币码（Stripe 同步写入为小写、WeChat 手工配置为大写）；仅强绑定（固定币种）解析端点保证大写规范化
- 程序化解析入参货币码须为 3 个大写 ASCII 字母且非 ISO 4217 保留码（`XXX`/`XTS`），否则拒绝

### 货币解析规则

- 解析键 =（产品/权益 + 计费维度[类型/周期] + 货币）；货币是过滤维度而非唯一键
- 同一产品在同一货币下可并存多个计费周期/类型（如 USD 月付 + USD 年付）；此时货币选择只缩小候选范围，用户仍须在所选货币内选择计费周期/类型
- 仅指定货币（未指定计费维度）且该货币下存在多行时，不得静默选择任一行；解析失败须 fail-loud，不使用默认价格（沿用既有解析约束，见 `docs/prd/billing/subscription.md`「业务规则与状态」）
- 货币解析仅对 Stripe 多 Price 产品生效；Creem、IAP 与 WeChat Pay 等 provider 侧定价渠道不参与

### Checkout 构造规则

- 货币解析只决定「选哪一行映射」；选中价格行后，Checkout 仍引用真实 Stripe Price / Creem 产品，构造方式不变
- Stripe 映射行缺失价格信息时拒绝下单（fail-loud），不产生零金额或串货币支付；显式指定价格行购买的既有路径行为不变
- provider/store 侧定价渠道（Creem、IAP、WeChat Pay）的价格由渠道侧决定，Herald 不做服务端价格解析；其映射行无 Herald 侧价格信息在解析/目录层属合法状态，不触发解析层 fail-loud。分层例外：WeChat Pay v3 无托管定价且下单必须传正数金额，价格由管理员在映射行手工配置（见 `docs/prd/billing/wechat-support.md`「业务规则与状态」）；WeChat 映射行在写入层即强制正数金额与合法货币（缺价或非正数价格在映射保存时被拒，「可缺价的映射行」中间状态不存在），下单构造层保留防御性二次守卫，不产生零金额订单

### api-ext 暴露规则

- 对每个可购权益聚合其启用映射行覆盖的货币集合并对外暴露；订阅类与一次性购买类映射均暴露货币
- 货币集合仅反映已启用映射行，不包含禁用映射行的货币
- 支持第三方应用按货币解析默认价格行：命中返回；无匹配即 fail-loud，不回退其他货币

### 数据隔离

- 不同 Realm 的货币集合与解析结果完全隔离；货币集合仅反映该 Realm 内启用映射行

### 异常与已知局限

- 同货币多计费周期且未指定计费维度：解析 fail-loud，不静默选价，不发起支付
- 非法货币码（含保留码 `XXX`/`XTS`）：解析请求被拒绝
- Stripe 映射行缺失价格信息：下单被拒绝（fail-loud），不产生零金额或串货币支付
- 渠道无可选货币价格（Creem/IAP/WeChat Pay）：降级为单一价格展示，不渲染货币切换器
- WeChat Pay 映射行未配置价格：写入层即拒绝（「可缺价的映射行」中间状态不存在，见上文 Checkout 构造规则）；下单构造层保留防御性二次守卫（要求正数金额，fail-loud）
- **Stripe Adaptive Pricing 启用导致的展示与实付货币不一致——已知展示局限**：Herald 缓存的产品基础货币为展示货币；若运营方在 Stripe 启用 Adaptive Pricing，Checkout 会按用户地区自动换算展示与扣款，可能出现购买页展示货币（基础货币）与用户实付货币不一致。以 Checkout 实际呈现为准，购买页对基础货币做标注，不在 Herald 侧做换算（不阻塞，不改同步）

## 功能与验收

- 购买页对 Stripe 多 Price 产品按货币分组、无预选货币；显式选择后展示该货币价格行；同货币多计费周期时用户可在货币组内选择周期
- 下单始终指向显式选定的映射行；扣款货币与展示一致，不出现串货币或零金额下单
- api-ext 对每个可购权益暴露支持货币集合，订阅类与一次性类均含货币；第三方应用可据此做货币切换与按货币解析
- 同货币多行且未指定计费维度时解析 fail-loud，不发起支付；无匹配货币即 fail-loud，不回退其他货币
- Creem / IAP / WeChat Pay 产品降级为单一价格展示，不渲染货币切换器
- 非法货币码在解析请求中被拒绝
- 购买页交互：无预选货币时先显示「请选择货币」提示；同货币组内列出可选计费周期/类型；提供货币切换；显式选定的货币不因刷新/选项刷新而静默变更（手动选择保留，选定货币消失时回到待选状态）
- 状态反馈：待选货币提示与解析失败（fail-loud）明确反馈；Stripe Adaptive Pricing 场景下对基础货币做标注，说明实际扣款以支付页为准
- 货币切换与购买场景必须突出所选货币的金额变化与不可逆风险提示

## API 相关约束

- 能力范围：货币维度解析属购买/默认解析能力的扩展；可购权益的「支持货币集合」聚合与按货币解析默认价格行属 api-ext 查询能力的扩展；Checkout 发起与履约沿用既有统一能力
- 访问控制：遵守 realm 隔离；api-ext 货币查询遵循既有 SDK/第三方应用访问控制（`billing.view`）；金额与积分变更必须可追溯
- Realm 边界：货币集合与解析结果按 Realm 隔离，货币集合仅反映该 Realm 内启用映射行
- 兼容性：项目未上线，无偏好货币承载，不做迁移兼容；与 Stripe/Creem/IAP/WeChat Pay、积分账本、订阅系统的详细契约下沉到技术设计

## 参考资料

- 用户故事：US-MC-003～006（`docs/user-stories/billing/multiple-currency.md`）；US-EM-007～009、US-BL-SYNC-001～004（`docs/user-stories/billing/entitlement-mapping.md`）；US-PA-001～004（`docs/user-stories/billing/payment-attempt.md`）
- 相关 PRD：`docs/prd/billing/subscription.md`（订阅计费/多价格目录基线）、`docs/prd/billing/stripe-payment.md`（Stripe 集成）、`docs/prd/billing/credit-bucket.md`（积分账户与履约路由）、`docs/prd/billing/wechat-support.md`（WeChat 映射行价格写入约束）
