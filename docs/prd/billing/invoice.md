# 发票

## 概述与范围

发票为 Realm 提供自研发票能力与外部 Provider 发票的只读同步展示：Realm Admin 配置销售方信息与发票策略，用户可从购买/订阅上下文申请发票，管理员审核开具，Stripe / Creem 的外部发票经 webhook 同步为只读镜像。核心能力：

- 销售方信息配置：Realm Admin 在 Billing 设置中一次性配置（公司名称、地址、邮箱、电话、税号），后续发票自动填充；含默认付款条款（default_payment_terms）
- 用户申请发票：Regular User 从购买历史或订阅历史上下文入口申请，系统预填并隐藏内部引用 ID；独立申请页保留手动填写引用的兼容路径
- 管理员审核开具：Realm Admin 审核用户申请，通过后开具或作废；管理员手动创建发票为辅助路径
- 发票管理：查看、编辑、作废（列表支持按发票编号与开票抬头模糊搜索）；行项目管理（添加、编辑、删除、排序）；费用计算（折扣、税费支持固定金额和百分比模式；运费仅支持固定金额模式）；发票状态机（draft → issued → paid / void / overdue）；发票编号自动生成（租户内按年递增，格式 INV-{YEAR}-{SEQ:04}，序号 4 位零填充）；买方信息管理（开票抬头含税号）；销售方税号必填；Regular User 查看自己的发票及申请状态；系统定时自动标记逾期发票；状态变更审计追踪
- 发票可关联 Subscription 与 Payment Attempt（上下文入口自动传递关联 ID；独立表单仍可手动填写）
- PDF 发票生成和下载
- 发票策略：Realm Admin 通过通用 Realm Config 管理面配置 `invoice_policy`（provider_first / manual_only / none）和每个支付平台的外部发票能力开关；计费侧在发票读写时读取并执行该策略
- Stripe 订阅发票同步：通过 webhook 自动同步 Stripe Invoicing 产生的发票数据（只读镜像）；Stripe 一次性购买发票同步（与 Creem inline 同步模式一致）；Creem 交易支付成功后同步税务数据
- provider-owned 发票在 Herald 中只读展示，禁止创建、编辑、开具、作废、标记已付
- 自研发票 Fallback：provider 不支持或未启用外部发票时，走 Herald 自研发票系统
- 发票来源 provider 标识（Manual / Stripe / Creem / Wechat）；发票列表按 provider 筛选

范围外：多格式导出（CSV / XLSX / XML，后续迭代立项）；邮件发送发票；Subscription 续费自动创建 Invoice；Payment Attempt 支付成功自动创建 Invoice（可关联但不自动生成）；在线支付集成（发票仅手动标记已付）；发票模板自定义；多币种自动转换；Herald 主动调用 Stripe Invoice API 创建发票（仅 webhook 被动同步）；Herald 主动调用 Creem API 查询交易税务（仅通过支付回调同步）。

前提依赖：Realm 系统（发票属 Realm 级别）；Account 系统（开票对象关联账户）；角色与权限系统（管理端 `billing.view` / `billing.manage`，用户端复用登录用户身份判断）；Subscription 与 Payment Attempt 系统（可选关联）。

## 业务规则与状态

### 自研发票规则

- 销售方信息前置条件：Realm Admin 必须先配置销售方信息（公司名称、地址、邮箱、电话、税号），否则用户无法提交发票申请
- 用户申请验证：用户申请发票需验证拥有对应的支付记录；申请时填写开票抬头信息（含税号），系统创建草稿发票（来源标记 user_application），销售方信息自动从 Realm 配置填充
- 用户申请发票时开票抬头税号必填，不可为空字符串
- 发票编辑时双方税号保持必填不变量：草稿部分更新中税号字段可省略（省略即保留原值）；一旦提供则不得为空字符串，更新后的持久化发票仍须保有双方税号
- 管理员审核开具：在发票列表中筛选待审核发票，审核通过后开具，审核不通过可作废并注明原因；审核时允许编辑草稿内容
- 列表搜索：支持对发票编号与开票抬头名称的不区分大小写模糊搜索
- 销售方默认付款条款：销售方配置含可选的 default_payment_terms，用户申请发票时自动填充为发票付款条款；管理员手动创建时也可单独指定
- 发票编号唯一性：发票编号在 realm + 年范围内唯一，格式 INV-{YEAR}-{SEQ:04}（序号 4 位零填充，如 INV-2026-0001）
- 编辑约束：仅 draft 状态可编辑行项目、费用和双方信息；编辑后自动重算金额
- 开具约束：空发票不可开具；开具时记录开票日期，支持以指定日期覆盖开票日期（默认为当天）；若存在到期日，则到期日必须不早于开票日期；开具时开票对象邮箱与电话至少需填写一个非空值，用于联系开票对象
- 标记已付约束：仅 issued / overdue 状态可标记已付；支持以指定时间戳覆盖实际付款时间（默认为当前时间）
- 作废约束：已付款发票不可作废；可作废 draft 和 issued 状态。边缘语义：已付款发票在全部 Credit Note 均已作废（退款金额归零、剩余应付恢复全额）时允许作废——等价于「该发票从未有效退款」；存在任一有效（非作废）Credit Note 时仍不可作废
- 来源标记：发票来源（admin_manual / user_application）需持久化，用于筛选和审计
- 关联可选：发票可关联 subscription 与 payment attempt，关联为可选，不触发自动行为
- 金额计算规则：行项目小计 = 数量 × 单价；发票小计 = 行项目小计之和；发票总额 = 小计 − 折扣 + 税费 + 运费；所有金额以最小货币单位（分）存储。折扣、税费、运费均以小计为基准计算，税费未考虑折扣影响（即税费不基于折后金额）
- 运费模式限制：运费仅支持固定金额（fixed）模式，不支持百分比模式

### Provider 发票规则

- 发票来源路由：根据支付尝试/订阅上的实际 payment_provider 和该 provider 的外部发票能力配置决定发票来源；不按产品或 Realm 全局决定
- `invoice_policy` 行为矩阵：

  | 操作 | provider_first | manual_only | none |
  |------|---------------|-------------|------|
  | 发票列表 | 展示自研 + 外部 provider 同步数据 | 展示自研数据 | 仅展示外部 provider 同步数据 |
  | 发票详情 | 外部发票只读，自研发票按现有逻辑 | 全部按现有逻辑 | 外部发票只读 |
  | 创建发票 | 仅 manual fallback 场景 | 允许 | 不允许 |
  | 编辑/开具/作废/标记已付 | 仅 manual 发票 | 全部允许 | 不允许 |
  | 用户申请发票 | 仅 manual fallback 场景 | 允许 | 不允许 |
  | PDF 下载 | 外部发票用外部 URL，自研发票用自研 PDF 生成 | 自研 PDF 生成 | 外部 URL |
  | 「View in Provider」链接 | 有外部托管页地址时显示 | 不显示 | 有时显示 |

  > 矩阵注：manual_only 列的「全部允许」仅指自研（provider=manual）发票。外部来源发票无论 invoice_policy 为何都不可经 Herald 操作（与「外部发票不可操作」两条约束并存时取更强一侧的只读约束），策略不放宽该只读约束。

- `invoice_policy` 默认值：Realm 未显式配置（无配置行或配置行被禁用）时默认按 provider_first 处理；各 provider 的外部发票能力开关缺省视为启用
- Creem MoR 约束：Creem 交易的发票必须由 Creem 管理；无论 invoice_policy 设置如何，Herald 不得为 Creem 交易创建 manual 发票
- Stripe 发票同步触发：通过 Stripe webhook 被动同步，处理发票生命周期事件——状态投影（created / finalized / paid / voided）与支付生命周期（payment_succeeded / payment_action_required / payment_failed），另经支付意图成功/失败事件补充交易支付结果；Herald 不主动调用 Stripe Invoice API 创建发票
- Stripe 一次性购买发票同步触发：通过 Stripe Checkout 完成（mode=payment）事件 inline 创建外部发票记录；以 checkout session 上的 Stripe invoice ID 作为外部发票 ID、payment_intent 作为外部订单号；状态直接为 paid
- Stripe 一次性购买发票数据来源：从 checkout session 提取金额、币种、支付意图等字段；账户归属从 metadata 的用户标识解析；买方快照（含邮箱）在该阶段不提取（字段置空），由后续发票生命周期事件携带的买方信息补齐（两阶段写入）
- Stripe 发票状态映射：Stripe draft → Herald draft，open → issued，paid → paid，void → void，uncollectible → void（Stripe 原始状态保留为外部状态）
- Creem 税务数据同步：Creem 交易支付成功后同步交易金额、税额、税区等税务信息作为发票记录
- Provider 切换兼容：Realm 从 manual_only 切到 provider_first 时，已有 manual 发票保持 manual 来源不变，策略切换只影响新发票的路由决策
- 发票编号规则：外部 provider 发票的本地编号由 Herald 合成为 `EXT-{PROVIDER}-{外部发票ID或订单ID}`（不采用 provider 自身分配的编号作为本地编号），自研发票使用 INV-{YEAR}-{SEQ:04} 格式
- Webhook 幂等性：复用既有支付事件幂等记录（外部事件 ID 唯一），重复 webhook 更新而非创建
- 外部发票不可操作：provider != manual 的发票禁止通过 Herald 执行创建、编辑、开具、作废、标记已付操作
- 权限复用：管理端继续使用 `billing.view` / `billing.manage` 权限控制，不新增发票细粒度权限

### 支付与发票归属

- 每次成功的 Stripe/Creem 托管支付产生一条支付尝试记录并映射且仅映射一张发票；扣款失败和零元周期不产生成功记录或发票
- 一次性外部发票归属支付尝试，订阅发票归属订阅，续费发票同时归属本次支付尝试和订阅
- Creem 每个成功续费周期同步一张只读发票；Herald 不为 Creem 主动开具或退款发票
- 暂时无法归属时标记为待归属并由补偿流程回填；重复 webhook 或补偿不得创建重复支付记录、发票或归属
- 管理员可发现并筛选「成功支付无发票」和「外部发票无归属」；普通用户不得看到内部支付尝试标识
- 强制归属只适用于新同步的第三方托管支付；历史空归属不回填，Manual 发票允许不关联支付

### Credit Note 与退款凭证

- Credit Note 叠加退款维度，不改变发票 paid 主状态；Stripe Credit Note 作废时回滚累计退款金额和剩余应付
- Stripe Credit Note ID 唯一，重复 created/voided 事件保持幂等；关联发票缺失时等待补偿，不创建孤儿记录
- 仅 provider=manual 且状态为 paid 的发票允许管理员记录 Manual Credit Note；金额为正且累计不得超过发票总额，创建后不可编辑、删除或撤销
- Stripe/Creem 发票拒绝 Manual Credit Note；provider 不匹配或退款金额越界必须明确拒绝或记录诊断
- 积分回收只由支付退款事件处理；Credit Note 同步和 Manual Credit Note 创建不重复触发积分回收

### 状态、权限与异常

- 发票状态机：draft → issued → paid / void / overdue
- 逾期标记：系统定时检查到期日已过的 issued 发票，自动标记为 overdue；自动逾期任务仅处理自研发票，外部 provider 发票的逾期或关闭状态由 provider webhook/API 同步驱动
- 审计追踪：所有状态变更操作记录审计事件（操作者、时间、变更内容）
- 权限边界：管理端接口通过 `billing.view` / `billing.manage` 权限检查控制访问（非直接检查 Realm Admin 角色），销售方信息配置需 `billing.manage`；用户端复用登录用户身份判断，Regular User 只能查询和申请自己的发票；通用 Realm Config 中的发票策略读取/写入分别使用 `settings.view` / `settings.manage`
- 外部发票状态：由 provider 驱动更新，Herald 只做状态映射和只读展示；自研发票状态机保持不变
- Provider 未启用外部发票能力：provider_first 策略下某 provider 未启用外部发票时，该 provider 的交易降级到 manual fallback
- Creem 无 PDF 地址：Creem 不返回发票 PDF，用户需通过 Creem 平台查看完整发票

## 功能与验收

- Realm Admin 能配置销售方信息，后续发票自动填充
- Regular User 能为已付款订单申请发票，看到申请状态变化；Realm Admin 能审核并开具或作废，也能手动创建发票（辅助路径）
- 金额计算准确无误，包括百分比税费和折扣；发票编号在租户内唯一且按年递增；状态变更全部记录到审计历史
- Regular User 只能查看和申请自己的发票，无法访问他人发票
- Realm Admin 能配置 invoice_policy 与各 provider 外部发票能力开关
- Stripe Invoicing 发票经 webhook 自动同步并正确映射状态；一次性购买（Checkout mode=payment）支付成功后自动创建外部发票记录
- 外部 provider 发票在管理端和用户端均为只读，无法通过 Herald 修改；Creem MoR 交易无法创建 Herald manual 发票，其税务数据只读展示
- 自研发票功能在 manual_only 和 fallback 场景下完全保持不变
- 发票列表能按 provider 筛选并区分显示不同来源
- 每次非零第三方支付均可定位到唯一发票，外部发票可直接定位到支付尝试或订阅；归属依赖暂时未就绪时补偿后恢复且不产生重复记录
- Stripe Credit Note 创建、部分退款和作废后，累计退款与剩余应付正确且发票主状态不变；管理员可记录 Manual 发票线下退款，金额越界和 provider 不匹配被明确拒绝
- 管理后台：Billing 区域提供 Invoices 菜单（仅按管理权限控制，不因未配置销售方信息或无发票而隐藏）；Billing 设置含销售方信息配置与发票策略区域（invoice_policy 选择 + 各已启用支付平台的外部发票能力开关）；列表展示编号、开票对象、金额、状态、来源、provider、到期日，支持状态、来源、provider 和日期筛选，外部发票行不显示操作按钮；待审核视图筛选来源为 user_application 且状态为 draft 的发票；详情页 provider != manual 时为只读模式并显示 provider 标识与「View in Provider」链接（有外部托管页地址时）；创建/编辑表单行项目动态增删、实时计算金额汇总；Issue / Void / Mark as Paid 按钮按当前状态启用/禁用；PDF 下载区分自研（IronPress）与外部（URL 重定向）
- 个人页面：Realm 已配置销售方信息时显示「My Invoices」菜单并提供「Apply for Invoice」入口（购买记录或订阅详情旁），未配置时隐藏；申请表单选择支付记录、填写开票抬头（名称、地址、邮箱、税号）与到期日（必填）；列表与详情展示编号、金额、状态、到期日、申请状态、provider 来源；Creem、Apple（App Store）与 Google（Google Play）同为 Merchant of Record，其交易申请入口不可用且不进入 Herald 发票体系（不受 invoice_policy 影响）；其他 provider 交易按 invoice_policy 决定是否可申请
- 状态反馈：操作成功显示成功消息；状态不合法时禁用按钮并提示原因；金额变动后实时更新汇总；操作外部发票时提示该发票由对应 Provider 管理

## API 相关约束

- 能力范围：发票 CRUD、销售方信息配置、开具/作废/标记已付、用户申请、PDF 下载与 provider 筛选位于计费侧；`invoice_policy` 及 provider 外部发票能力开关的写入复用通用 Realm Config 能力（realm 由 admin 会话钉定），计费侧只读取并执行策略
- 访问控制：管理端接口经 `billing.view` / `billing.manage` 权限检查；用户端复用登录用户身份；Realm Admin 可管理本 Realm 所有发票，Regular User 只能查询和申请自己的发票
- Realm 边界：发票按 Realm 隔离；发票编号在 realm + 年范围内唯一；发票策略配置按 Realm 独立，provider 能力开关按 Realm + Provider 独立
- 兼容性：发票响应中的 provider 等外部发票相关字段可选，缺省 provider=manual；自研发票的全部行为不变

## 参考资料

- 用户故事：US-IV-001～012（`docs/user-stories/billing/invoice.md`）；US-IF-001～011（`docs/user-stories/billing/invoice-fallback.md`）；US-PM-001～004（`docs/user-stories/billing/payment-invoice-mapping.md`）
- 相关 PRD：`docs/prd/billing/subscription.md`（订阅计费）、`docs/prd/billing/stripe-payment.md`（Stripe 集成与 webhook 事件）、`docs/prd/billing/points.md`（支付退款事件驱动积分回收）
