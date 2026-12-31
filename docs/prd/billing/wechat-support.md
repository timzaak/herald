# WeChat Pay 支持

## 概述与范围

WeChat Pay v3 是面向微信生态的收款渠道，与 Stripe、Creem、App Store / Google Play 内购（IAP）并列，覆盖微信用户的订阅与积分包购买。核心能力：

- 两类支付场景，均走统一下单：**Native（PC 扫码）**——PC 浏览器内生成 WeChat 收款二维码、前端轮询支付状态、扫码支付成功后履约；**JSAPI（微信内网页/小程序唤起）**——在微信生态内直接唤起微信支付完成付款
- WeChat Pay 凭据的多租户配置（每 Realm 独立）：appId、mchId、商户私钥、证书序列号、APIv3 Key、回调通知地址；配置创建后 WeChat Pay 出现在本 Realm 可用支付平台列表中
- 微信平台证书运行时自动获取与过期前自动刷新（无需手工预置）
- WeChat 回调接收：平台证书 RSA-SHA256 验签、APIv3 Key 的 AES-256-GCM 解密、回调幂等
- 履约完全复用既有统一链路：支付尝试 → 统一履约（订阅 / 积分包 / 一次性积分），不另建独立订单表或独立履约服务
- 前端在购买入口新增 WeChat 分支：Native 渲染二维码 + 状态轮询，JSAPI 唤起支付

范围外：WeChat OAuth 登录链路（JSAPI 所需 openid 由调用方通过既有微信登录链路取得并随下单请求传入，获取 openid 本身不在支付渠道范围，见 `docs/prd/auth/wechat-oauth.md`）；私钥/凭据的应用层加密（沿用通用配置现有明文存储 + `is_secret` 标记，与现有 Stripe/Creem 凭据一致，后续若所有 provider 凭据统一加密则一并受益）；WeChat 托管产品目录同步（WeChat Pay v3 无等价的产品目录概念，entitlement mapping 中 WeChat 的商品 ID/价格由管理员手工配置）；H5 支付、App 支付、付款码支付等其他 WeChat Pay 场景；WeChat 侧的退款/争议处理（不实现退款回调与争议状态，沿用现有 Stripe/Creem 退款模型时再统一规划）；WeChat 自动续费（委托代扣，商户按周期主动扣款）——延后为独立后续能力，本期 WeChat 订阅型产品为固定期、单次付款、到期后需用户重新购买，系统不自动扣款（订阅建模见 `docs/prd/billing/pay_model.md`）；第三方 WeChat Pay SDK（不引入任何会拉入 native-tls/openssl 的第三方 SDK）。

前提依赖：既有 Billing 体系（订阅计费见 `docs/prd/billing/subscription.md`、积分系统见 `docs/prd/billing/points.md`、统一支付尝试与履约见 `docs/user-stories/billing/payment-attempt.md`）；非续期订阅建模（WeChat 订阅型产品复用 `docs/prd/billing/pay_model.md` 的非续期订阅）；既有 Stripe/Creem 集成模式（作为新增渠道的结构与边界参考，见 `docs/prd/billing/stripe-payment.md`）；既有微信 OAuth 登录（JSAPI 场景的 openid 来源）；Realm 管理与权限系统（配置写入需 `settings.manage`，查看需 `settings.view`，与所有支付平台配置共用统一的 Realm 配置权限面；`billing.*` 权限用于账单与产品管理面）；微信商户资质（Realm Admin 需自行在微信支付平台完成商户入驻并取得凭据）。

## 业务规则与状态

### 配置管理规则

- 每个 Realm 可配置独立的 WeChat 商户账户；通过通用支付平台配置能力管理（与 Stripe/Creem 同一配置入口与模式）
- WeChat 特有配置项：appId、mchId、商户私钥（PEM 文本）、证书序列号、APIv3 Key、回调通知地址；平台公钥可选，手工配置时作为验签覆盖来源，未配置时由系统运行时自动下载平台证书用于验签
- 敏感字段（商户私钥、APIv3 Key）必须以 `is_secret` 标记存储；查看时显示脱敏信息
- 编辑时敏感字段为可选，留空则保留现有值；非敏感字段正常更新（与现有 Stripe/Creem 行为一致）
- 只有持 `settings.manage` 的管理员可更新、持 `settings.view` 可查看 WeChat 配置
- 删除配置前必须检查是否有活跃订阅，存在活跃订阅时拒绝删除（与现有 provider 删除保护一致）

### 平台证书规则

- 平台证书由系统运行时按需从微信自动下载并本地缓存，不要求管理员手工预置；缓存到期、验签遇到未知证书序列号或证书已过期时按需重新下载替换（信任窗口足以覆盖微信平台证书约 12 个月的轮换周期）
- 平台证书用于 WeChat 回调验签；证书缺失、过期或下载失败时回调被拒绝，错误通过请求失败与服务端结构化日志暴露；当前无独立的证书临期告警指标

### 下单与履约规则

- 下单复用统一支付尝试：商户订单号（`out_trade_no`）写入支付尝试的 provider 引用，回调按它反查支付尝试
- 金额以整数分表示（WeChat 协议要求），与现有 Stripe/Creem 的最小货币单位口径一致；映射行价格由管理员手工配置且在写入层强制正数金额与合法货币，下单构造层保留防御性二次守卫（要求正数金额），不产生零金额订单
- Native 二维码有效期与支付尝试过期时间取一致（不超过 WeChat 单订单 2 小时上限）
- 履约完全走既有统一链路：支付尝试成功 → 按购买类型完成发放，provider 无关
- WeChat 订阅型产品以非续期订阅履约：单次付款、有效期固定、到期后需用户重新购买，系统不自动扣费（积分包/买断为一次性发放）；与 Stripe 订阅的自动续费语义不同（非续期订阅语义见 `docs/prd/billing/pay_model.md`）
- JSAPI 下单必须校验调用方传入的 openid；缺失 openid 时拒绝下单。web 前端以 URL 参数（`wechatOpenid`）作为调用方传入 openid 的显式契约：微信内置浏览器内仅当该参数存在才按 JSAPI 场景下单，缺失时展示「需先完成微信登录」并不派发订单；非微信环境一律 Native
- 下单支付场景仅接受 `native` / `jsapi`；未知场景值将被拒绝，不静默回退
- WeChat 不参与既有 provider 产品目录同步流程（无托管目录概念）

### 回调与幂等规则

- WeChat 回调必须用缓存的平台证书进行 RSA-SHA256 验签；验签失败拒绝处理
- 回调签名时间戳仅接受服务器当前时间前后 900 秒的窗口，超出窗口按重放风险拒绝
- 回调密文必须用 APIv3 Key 进行 AES-256-GCM 解密
- 回调按外部事件 ID 幂等，复用既有支付事件记录；回调金额必须与本地支付尝试记录的金额一致，不一致时拒绝履约并记录诊断
- 回调接收层不在同一请求内重试；已通过验签并落入支付事件记录、但业务处理失败的事件由后台任务自动扫描重试，同时仍可依赖微信重发
- 回调事件纳入既有 Webhook 补偿入口，支持自动或人工重放；重放同样幂等

### 数据隔离与安全

- 不同 Realm 的 WeChat 配置、支付数据完全隔离；Regular User 只能看到自己的支付与购买记录；Realm Admin 只能查看与操作本 Realm 的 WeChat 配置与数据
- 商户私钥、APIv3 Key 不得暴露给前端；回调端点必须验证微信签名；所有支付操作必须通过 HTTPS
- 已认证或已验签的 WeChat 配置变更与支付处理结果记录系统审计：配置写入/删除、履约成功、非成功状态、金额不符等拒绝分支及补偿重放；验签/解密前即失败的未认证请求只写结构化运行日志，避免外部伪造请求污染租户审计流

### 状态与异常

- 支付尝试状态（复用既有，非 WeChat 新增）：待支付、需操作、已成功、已失败、已取消、已过期（六态状态机）；语义见 `docs/user-stories/billing/payment-attempt.md`
- 二维码过期：前端停止轮询并提示「二维码已过期」，提供重新获取入口
- 扫码后支付失败：前端展示支付失败并提供重新支付入口，不发放任何权益
- 回调延迟到达：前端按支付尝试状态轮询，回调到达后状态更新；与既有 Stripe/Creem 行为一致
- 平台证书过期且按需刷新失败：回调验签失败、支付中断；通过请求错误与结构化日志诊断
- 签名验证失败、金额不符、解密失败：拒绝处理，不更新支付状态，不触发履约
- JSAPI 缺少 openid：拒绝下单并提示需先完成微信登录

## 功能与验收

- Realm Admin 可创建、查看（脱敏）、更新、删除 WeChat Pay 配置
- 系统可自动获取并刷新微信平台证书，回调验签不因证书过期中断
- Native 下单 → 扫码 → 回调 → 履约端到端成功；JSAPI 唤起 → 支付 → 履约端到端成功
- 重复回调不会重复发放权益或重复创建订阅
- 验签失败、金额不符、解密失败的回调被拒绝且不触发履约
- JSAPI 缺失 openid 时下单被拒绝
- 不同 Realm 的 WeChat 配置与支付数据完全隔离
- 所有已认证的配置变更与已验签支付处理记录审计日志；验签/解密前的拒绝仅进入运行日志
- 管理入口：支付平台配置管理页面管理 WeChat Pay 配置（与 Stripe/Creem 同一入口）；关键操作路径覆盖配置创建表单（含商户凭据与回调地址）、配置编辑（密钥轮换、可选平台公钥覆盖）、配置删除
- 用户购买路径（Native）：PC 浏览器选择套餐/积分包 → 选择 WeChat Pay → 展示二维码与倒计时 → 轮询状态 → 成功/过期/失败反馈
- 用户购买路径（JSAPI）：微信内网页选择套餐/积分包 → 选择 WeChat Pay → 唤起微信支付 → 成功/失败反馈；openid 由集成方经页面 URL 参数传入，缺少 openid 时禁用或拒绝下单并提示需先完成微信登录
- 状态反馈：敏感信息脱敏显示、二维码倒计时、支付成功/过期/失败的明确反馈、回调同步中的状态说明；平台证书由系统自动维护，证书异常经运行诊断发现，手工配置的平台公钥作为兜底覆盖
- 权限可见性：仅 Realm Admin 可访问 WeChat 配置管理；终端用户仅在 Realm 已启用 WeChat 且所选套餐/积分包已配置 WeChat 映射时看到 WeChat Pay 选项
- 支付场景必须突出金额变化与不可逆风险提示

## API 相关约束

- 能力范围：WeChat 配置的读写复用通用支付平台配置能力；下单复用统一支付尝试发起能力；回调接收为 WeChat 专用的公共端点（与 Stripe/Creem 的公共回调端点并列）；履约复用统一履约链路；不在 PRD 中列出端点、schema 或状态码细节
- 访问控制：遵守 realm 隔离；配置写入需 `settings.manage`，查看需 `settings.view`；回调端点为公共端点但必须通过微信签名验证；金额与积分变更必须可追溯；回调必须幂等
- Realm 边界：每个 Realm 使用独立的 WeChat 回调地址，realm 从路径提取实现多租户隔离（与 Stripe/Creem 一致）
- 兼容性：WeChat 不参与既有 provider 产品目录同步，entitlement mapping 中 WeChat 的商品 ID/价格由管理员手工配置；与微信 API、积分账本、订阅系统的详细契约下沉到技术设计或接口说明

## 参考资料

- 用户故事：US-WP-001～005（`docs/user-stories/billing/wechat-support.md`）；US-PV-001～004（`docs/user-stories/billing/payment-provider.md`）；US-PA-001～004（`docs/user-stories/billing/payment-attempt.md`）
- 相关 PRD：`docs/prd/billing/subscription.md`（订阅计费）、`docs/prd/billing/pay_model.md`（非续期订阅与买断建模）、`docs/prd/billing/stripe-payment.md`（同类支付渠道参考）、`docs/prd/billing/points.md`（积分系统）、`docs/prd/auth/wechat-oauth.md`（JSAPI openid 来源链路）
