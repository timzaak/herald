# Herald v0.8 → HEAD 人机交互（UX/HCI）走查报告

- **日期**：2026-12-26
- **范围**：`git log v0.8.0..HEAD`（37 提交，abcdbcf0）
- **性质**：一次性评估报告，非权威；问题修复后本文不再更新
- **方法**：功能盘点（git log + PRD/用户故事索引）→ 标准调研（Nielsen / WCAG 2.2 / ISO 9241-110）→ 重启 demo 环境（`Demo Doctor: HEALTHY`，指纹 abcdbcf0 与 HEAD 一致）→ 子 agent 经常驻 Playwright REPL **逐步单动作操纵无头浏览器**（每步一动作一观察：截图 / 可见文本 / computed style / 网络请求），全程未批量执行自动化脚本、未修改任何业务代码。27 张截图存 `/tmp/ux-walkthrough-screens/`（临时目录，随系统清理）。

## 0. 环境与配置变更披露（诚实声明）

- 为体验手机号功能，走查中**经产品自身 UI** 为 realm-001 配置了演示 SMS 通道（假 Aliyun 凭据）并开启手机登录，**该状态保留**（demo 为一次性环境，重新播种即重置）。
- 临时创建的 Google OAuth 提供商、测试 Client App（ux-walkthrough-app）、测试 MCP server 均已通过 UI 删除（删除确认对话框均验证）；Legal consent 开关试关后已恢复开启；邮件模板对话框未保存。
- 走查结束已运行 `uv run scripts/demo-stop.py` 停止 demo 环境，日志保留在 `log/backend-demo.log.{out,err}`、`log/frontend-demo.log.{out,err}`。

## 1. v0.8 至今功能清单

### 1.1 用户可通过 UI 体验（本次走查对象）

| 功能 | 来源提交 | UI 入口 |
|---|---|---|
| 登录页 password-first 重设计 | a4bd0e33 | `/<realm>/auth/login` |
| OAuth 提供商品牌图标按钮 | 4567c259 | 登录页第三方按钮 |
| 手机号登录（SMS OTP）+ 短信防枚举反馈 | 9ec335da | 登录页 SMS 模式 |
| 手机号策略门控（Client App 级）+ SSO 跨应用 reauth UI | f5615953 | Client App 表单 / 认证拦截层 |
| 短信多通道路由配置 UI | f5615953 | 设置页 SmsRoutingPanel |
| 租户邮件模板管理 | 986ff359 / b146c43a / 86f1d357 | 设置页 EmailTemplatesPanel |
| 用户自助首选语言写回与全站同步 | 8d4f7d93 | 语言切换器 + `PUT /api/user/profile/locale` |
| 认证邮件语言解析与持久化 | d6377cbd | 后端为主（UI 同步是其输入） |
| 外部 MCP 白名单管理 + consent 展示 | 2b7adaf2 / fe868ae5 / 2d18344e | 设置页 ExternalMcpResourcesTab |
| Realm 级协议同意开关（内部部署） | 4fc74a41 | 设置页 Legal tab |
| 占位邮箱绑定流程 + OAuth 视为同意 | 660140c2 | `user/bind-email` / consent 页 |
| 同意展示（登录/注册/OAuth 场景） | e1e6bab4 等 | 注册页、consent 页 |

### 1.2 纯后端 / 基础设施（不进浏览器走查）

Redis 可选化（in-process moka 缓存，01675833 / a6f21811）；Docker 镜像层优化（11337370 / 226210fc）；rmcp 3.16 升级（0e0bbc4e）；CI 分步日志（fc7fd3ed）、Node 26 升级（ce19280a）；Web/Rust/Node SDK 同步更新（locale、transport、auth 等）；docs-web 落地页重设计（独立文档站，不在 demo 环境内，按约定跳过）。

## 2. 走查依据的标准与 12 条清单

来源体系：Nielsen 10 大可用性启发式（NN/g）、WCAG 2.2 Level A/AA、ISO 9241-110:2020 对话原则。每条按「通过 / 违规（附证据）/ 不适用」三态记录。

| # | 清单项 | 来源 |
|---|---|---|
| 1 | 系统状态可见性与加载反馈（loading/禁用态，无静默无响应） | N#1/#10；ISO 自我描述性 |
| 2 | 语言匹配与文案质量（无术语、错误栈、内部 ID 泄露） | N#2 |
| 3 | i18n 一致性（无漏翻、无中英混排残留、变量渲染正确） | N#2/#4 衍生 |
| 4 | 用户控制与自由（可取消/可撤销，危险操作有出口） | N#3；ISO 可控性 |
| 5 | 一致性与标准（同词同形、按钮/导航一致） | N#4；WCAG 3.2.3/3.2.4 |
| 6 | 错误预防（防重复提交、二次确认、前置校验） | N#5 |
| 7 | 识别而非回忆（标签常显、导航高亮、图标有 aria-label） | N#6 |
| 8 | 灵活性与效率（不重复输入、合理默认值） | N#7；WCAG 3.3.7 |
| 9 | 美学与极简（无干扰、空态有意义） | N#8 |
| 10 | 表单语义与错误识别恢复（错误文本定位字段+建议、label 关联、name/role/value） | N#9；WCAG 1.3.1、1.4.1、3.3.1、3.3.2、3.3.3、4.1.2 |
| 11 | 键盘可达与焦点可见（Tab 走通、焦点不被清掉/遮挡） | WCAG 2.1.1、2.4.7、2.4.11 |
| 12 | 对比度与点击目标（文本 ≥4.5:1、控件 ≥3:1、目标 ≥24px） | WCAG 1.4.3、1.4.11、2.5.8 |

## 3. 逐功能评估（A–H）

### A. 登录页 password-first 布局 + OAuth 品牌图标

**路径**：`/admin/auth/login` → `/realm-001/auth/login` → 空提交 → 错误密码提交 → 语言切换 → 配置 Google 提供商后回看。
**截图**：`A1-admin-login-en.png`、`A2-realm001-empty-submit.png`、`A3-realm001-wrong-password.png`、`A4-realm001-login-zh.png`、`A5-login-with-oauth.png`

| 清单项 | 结论 |
|---|---|
| 1 状态可见性 | 通过：提交时按钮禁用+文案变 "Logging in..."（eval 实测 `btnDisabled:true`） |
| 2 语言匹配 | **违规**：错误横幅 "invalid credentials (3b9771b5-…)" 泄露内部追踪 UUID；小写开头 |
| 4 一致性 | 通过：admin 与 realm-001 登录页同构，错误横幅样式一致 |
| 5 错误预防 | 通过：客户端先校验（空提交不发请求，实测无网络调用） |
| 7 识别回忆 | 通过：错误就地显示、字段标签常显 |
| 8 极简 | 通过（admin 页 "Create Your Own Realm" 营销卡略分散注意力）；**违规（次要）**：TanStack Query devtools 按钮出现在页面右下角 |
| 9 错误恢复 | **违规**：空用户名报 "Invalid input"（应为“必填”），空密码报“至少 8 字符”（实际问题是空） |
| 10 表单语义 | **违规**：字段错误 `<p>` 无 `role=alert`、input 无 `aria-invalid`/`aria-describedby`（实测均 null）；input 有 `<label>` 关联 ✓ |
| 11 键盘 | **违规**：Tab 顺序合理、焦点 ring 存在（box-shadow 实测）；但密码可见性按钮 `tabindex="-1"` 键盘不可达 |
| 12 对比度 | **违规**：输入框边框 `oklch(0.13 0 0 / 0.12)` 混合后约 **1.1:1**（要求 ≥3:1）；语言切换器 84×20px <24px。正文对比度全过：正文 16.3:1、muted 6.7:1、destructive 红 ~5.6:1、登录按钮 19:1（OKLab→线性 RGB 实算） |
| OAuth 图标 | 通过：配置后渲染官方四色 G 图标 + "Google" 文案，“或继续使用”分隔线清晰；**违规（次要）**：创建成功 toast 显示 `OAuth 提供商 "new" 创建成功`，未用实际名称 |

### B. 手机号登录（SMS 模式）

**路径**：设置页启用 SMS 通道+手机登录 → 登录页 "SMS code login" 入口 → 非法号码 "123" 发送 → 13800138000 发送 → 验证码阶段 → 错误码验证。
**截图**：`B1-login-with-sms-entry.png`、`B2-sms-form.png`、`B3-code-entry.png`

| 清单项 | 结论 |
|---|---|
| 1 状态可见性 | 通过：发送后立即切换到验证码阶段；"Resend in 292s" 倒计时可见 |
| 2 语言匹配 | **违规**：非法号码错误 "Invalid phone number (0a28aa0a-…)" 带 UUID |
| 4 用户控制 | 通过："Use password sign-in instead" / "Back to phone number" 双向返回 |
| 6 错误预防 | 通过：非法号码服务端 400 且表单仍可用 |
| 7 识别回忆 | 通过：验证码阶段显示掩码 "Code sent to 138\*\*\*\*8000" |
| 8 灵活效率 | 通过：placeholder "+86 138 0013 8000" 示范格式 |
| 10 表单语义 | **违规**：同 A（错误无 aria 关联）；分格输入 label "6-digit code 1..6" 关联 ✓ |
| 11 键盘 | 通过（注）：分格 18×48px 宽度 <24px 目标（边缘）；自动跳格正常 |

**未能体验（如实注明）**：真实收码与成功登录。原因三层：① demo 无真实短信通道（假凭据）；② demo 缓存为内存态（无 Redis smsotp 键可注入）；③ 13800138000 在 demo DB 未绑定账号，send 返回统一 200 是反枚举设计（US-SP-003），根本不生成码。错误码分支已实测（POST 400 + 清格）。

### C. 用户资料页手机号区

**路径**：user@realm-001.com 登录 → `/realm-001/user/profile` → Security → Phone tab → Bind phone 对话框（密码验证 → 手机号+发码）→ 错误密码 → 正确密码 → 发码（502）→ Cancel → 切中文复核。
**截图**：`C1-user-profile-en.png`、`C2-phone-security-en.png`、`C3-bind-phone-dialog.png`、`C4-bind-phone-step2.png`、`C5-phone-security-zh.png`

| 清单项 | 结论 |
|---|---|
| 1 状态可见性 | 通过：身份验证失败有明确文案；发送失败有错误显示（但文案误导，见下） |
| 2 语言匹配 | 通过："The password you entered is incorrect."（无 UUID，质量好）；**违规**：502 显示 "Server error. Please try again later. (uuid)"——实际是 SMS 上游发送失败，重试永远无效 |
| 4 用户控制 | 通过：Cancel + Close(X) 实测关闭 |
| 5 一致性 | **违规（轻）**：Verify/Cancel 竖排堆叠在内容区左上，与全站对话框页脚横排惯例不一致 |
| 5 错误预防 | 通过：两步绑定（先验身份）是好设计 |
| 7 识别回忆 | 通过：分步指引清楚 |
| 8 灵活效率 | 通过："Any writing form (bare, +86, 0086 or with separators) is accepted." |
| i18n | 通过：中文完整（“绑定手机号后可使用短信验证码登录”等），无漏翻 |

**未测**：换绑/解绑对话框（账号无已绑定手机且验证码无法真实接收）。手机号入口在 Security→Phone tab 下（位置合理，与“资料页手机号区”的说法有差异，如实注明）。

### D. 首选语言切换与同步

**路径**：管理后台 → 欢迎弹窗（`D1-dashboard-overlay.png`）→ 跳过 → 侧栏底部语言切换器 → English → Network 观察 → 刷新验证。

| 清单项 | 结论 |
|---|---|
| 1 状态可见性 | 通过：切换即时全站生效，无需刷新 |
| 3 用户控制 | **违规（轻）**：登录页切语言**清空已填写的表单内容**（实测 email/password 被重置） |
| 5 一致性 | 违规（轻）：登录页 trigger 84×20 vs 后台 Select 223×32，两种形态 |
| i18n | 通过：localStorage `herald-locale` 正确；刷新保持实测通过；登录后 `PUT /api/user/profile/locale` 200 实测发出；后台图表月份标签仍英文（轻微） |

### E. Realm 管理后台设置页（`/realm-001/manage/settings`）

**E1 SMS 面板**（`E1-sms-tab-en.png`）：三段结构清晰（SMS channel / Phone login / Multi-channel region routing）；把设计约束讲给管理员（"Requires the SMS channel to be configured first (fail-closed)."）✓；保存通道 POST 200 + toast ✓；开关 aria-checked 实测 ✓。问题：开关即时翻转但保存分离，忘点 Save 时显示与实际不符（P3）。

**E2 邮件模板 EmailTemplatesPanel**（`E2`–`E4`）：5 类模板 + "Add language variant" + "Built-in default" 徽章 + `{{brand_name}}` 变量预览 ✓；清空 Subject 保存 → PUT 400 + 字段旁红字 "subject must not be blank" 定位准确 ✓；Cancel/Esc 实测关闭。问题：Esc 后焦点回 BODY 而非触发按钮（P3）。未测：Preview、Add language variant、Delete 回退（模板已是默认态无 Delete 按钮，回退机制在列表头有文字说明）。

**E3 外部 MCP 白名单**（`E5-mcp-added.png`）：**走查中质量最高的面板之一**。有意义的空态；Add server 对话框 scopes 空值语义解释佳（"Empty by default = strictest…"）；空提交字段级校验（"Resource URI is required."）；新增成功 toast + 表格行；行内禁用后果警告；Delete 确认含名称与后果，Cancel/Delete 实测。清单 1/3/5/9/10 全通过。

**E4 Legal 同意开关**（`E6-legal-tab.png`）：开关旁解释完整（"When enabled, registration and every login entrance require accepting…"）✓。**违规**：点击开关**立即 PUT 生效**（实测 PUT `/api/legal/admin/settings` 200），无确认对话框、无成功/失败 toast——全租户级合规开关误点即改变所有注册/登录入口（P3，建议加确认+反馈）。

### F. Client App 手机号策略表单

**路径**：Client Apps → Add → Basic 填 ID/名称 → Security tab 查看 Phone capabilities → "Binding only" → 不填 Redirect URIs 点 Create（观察静默失败）→ 补 URI → Create 成功 → Delete 清理。
**截图**：`F1-client-app-security.png`、`F2-app-created-toast.png`

| 清单项 | 结论 |
|---|---|
| 1 状态可见性 | **违规（P2）**：必填 Redirect URI 缺失时点 Create **完全无反应**——无网络请求、无 toast、无错误元素（实测 0 个）。原因：校验错误属于未挂载的 Redirect URIs 区块，错误无处渲染。用户视角是“按钮坏了” |
| 2 语言匹配 | 通过（注）：policy 解释含内部枚举名（"bind_only = binding only…"），面向管理员可接受 |
| 6 错误预防 | 通过：删除应用有确认（"This action cannot be undone"） |
| 7 识别回忆 | 通过：Basic/Redirect URIs/Security/Appearance 分区 + 必填星号 |
| 8 灵活效率 | 通过：phonePolicy 默认 Inherit；TTL 1d–90d 预设按钮 |
| 10 表单语义 | **违规**：同 #1；其余字段 label 关联 ✓ |
| 手机策略可理解性 | 通过：五选项+边界说明（"can only narrow… never widen"）；defaultLocale 解释指向未展示的 "priority 3 of 4"（P3 疑惑点） |
| 保存反馈 | **违规（P2）**：一次性 client secret 只在自动消失的 toast 中展示（"save it — it will not be shown again"），数秒即逝极易丢失；站内 reset-password 已有模态+复制模式（`reset-password-result-dialog`），应复用 |
| 表格 | **违规（P3）**：1280px 下横向溢出，herald-mcp 行禁用警告文字截断为竖排碎片 |

### G. SSO reauth（静态评估，未真机走查）

未真机触发（需 OIDC 下游客户端+会话策略，超出时间窗口）。基于 `frontend/src/components/auth/sso-reauth-panel.tsx`、`reauth-factor-form.tsx` 与 en/zh 文案实读：

- 提示清晰度 通过：`sso_description` 把“为什么”（应用要求非 SMS 因素）和 `sso_switch_description` 把“会发生什么”（当前会话保持登录）都讲清；`sso_no_factors` 给出“联系管理员”出路。
- 按钮文案 通过：Verify / Verifying… / Retry / Cancel 语义明确。
- 取消路径 通过：三态（no-factors/begin-error/ready）都有 Cancel；验证中 `disabled` 防误关；点击遮罩有意屏蔽（源产品会话保持完整，代码注释明确）。
- 错误恢复 通过：外部错误（ticket 过期）与内部错误统一展示；begin-error 有专用 Retry。
- i18n 通过：reauth.* 13 键 en/zh 全覆盖（实读比对无缺失）。
- 静态小项（P3）：idle/loading 阶段过早显示 "Verifying…"（实际在加载因子列表）。

### H. 注册页与同意展示

**路径**：登出 → `/realm-001/auth/register`（consent 开启，en/zh 各一遍）→ 空表单不勾同意提交。
**截图**：`H1-register-en.png`、`H2-register-errors-zh.png`

| 清单项 | 结论 |
|---|---|
| 5 错误预防 | 通过：consent checkbox 必勾，未勾提交有明确错误 |
| 9 错误恢复 | 通过（轻违）：五个字段级错误中文齐整；“邮箱地址无效”对空邮箱仍是 invalid 而非“必填”（同 A-9 模式） |
| 10 表单语义 | 通过（注）：checkbox role/aria-checked ✓；错误 `<p>` 无 role/id 关联（全站模式） |
| i18n | 通过：整页中文完整；consent 行内嵌协议链接 |
| 一致性 | 通过：登录/注册同意文案同源 |

**未测**：完整注册成功路径（避免制造测试账号）。

### 移动端抽查（375×667）

- 登录页（`M3-login-mobile.png`）：通过——无横向滚动，表单满宽。
- 管理后台（`M2-manage-mobile.png`）：**违规（P3）**——侧栏固定占屏、内容挤压到文字竖排，无折叠导航。若定位纯桌面可接受，建议加最小宽度提示。

## 4. 问题汇总（18 项）

| # | 问题 | 严重度 | 违反清单 | 复现步骤 | 实际 vs 期望 |
|---|---|---|---|---|---|
| 1 | 服务端错误文案泄露内部追踪 UUID（登录/SMS 发码/验码/绑定发送 4 处实测） | **P2** | #2 | 错误密码登录；非法手机号发码 | "invalid credentials (uuid)" vs 纯用户文案，UUID 只留日志 |
| 2 | Client App 创建：必填 Redirect URI 缺失时 Create 完全静默无响应 | **P2** | #1/#10 | 新建 app 不填 Redirect URIs → Create | 无任何反馈 vs 显示错误并定位到 Redirect URIs 区块 |
| 3 | 一次性 client secret 仅在自动消失的 toast 中展示 | **P2** | #1/#4/#6 | 创建 Client App 后等待数秒 | toast 即逝 vs 复用 reset-password 的模态+复制模式 |
| 4 | 密码可见性切换按钮 `tabindex=-1`，键盘不可达 | **P2** | #11 (2.1.1) | Tab 遍历登录页 | 跳过 vs 纳入 Tab 序 |
| 5 | 表单字段错误无 aria-invalid/aria-describedby/role=alert（登录/注册/模板/绑定对话框） | **P2** | #10 (3.3.1/4.1.2) | 屏幕阅读器用户空提交 | 仅红字视觉 vs 错误编程关联字段 |
| 6 | 绑定手机发送失败（502）文案 "Server error…try again later" 误导 | **P2** | #2/#9 | 无有效 SMS 通道点 Send code | 重试无意义 vs 指明短信通道失败并建议检查配置 |
| 7 | Legal consent 开关点击即时生效，无确认无反馈 | P3 | #3/#5/#1 | 设置→Legal→点开关 | 全租户开关立即 PUT vs 确认+成功提示 |
| 8 | 语言切换清空登录表单已填内容 | P3 | #3 | 登录页填一半切语言 | 输入丢失 vs 保留 |
| 9 | 空字段报 "Invalid input/邮箱地址无效” 而非“必填” | P3 | #2/#9 | 空表单提交 | 误导性 vs "is required" |
| 10 | 输入框边框对比度 ~1.1:1 | P3 | #12 (1.4.11) | computed style 实测 | ≥3:1 |
| 11 | 语言切换器 20px 高，<24px 点击目标 | P3 | #12 (2.5.8) | 尺寸实测 | ≥24px |
| 12 | Client Apps 表格 1280px 横向溢出、警告文字截断 | P3 | #8/#12 | 打开列表页 | 完整可见 vs 滚动/截断处理 |
| 13 | 管理后台 375px 不响应式（内容挤压竖排） | P3 | 移动可用性 | 手机宽度打开 /manage | 折叠导航 vs 固定侧栏 |
| 14 | Provider 创建 toast 显示 "new" 而非提供商名 | P3 | #2/#4 | 设置→提供商→创建 Google | “「Google」创建成功” |
| 15 | TanStack devtools 按钮泄漏到所有页面 | P3 | #8 | 任意页面右下角 | 不出现在非 dev 构建 |
| 16 | Esc 关闭对话框后焦点回 BODY 不回触发钮 | P3 | #11 | 模板对话框 Esc | 焦点回 Edit 按钮 |
| 17 | 后台图表月份英文 / 审计表原始操作码混排 | P3 | #2/i18n | 中文仪表盘 | 本地化或按 code 渲染 |
| 18 | 绑定对话框按钮竖排布局与全站页脚横排不一致 | P3 | #4 | Security→Bind phone | 统一布局 |

## 5. 总体结论

**人机交互整体友好度：良好偏上，短板集中在错误呈现层与跨页面一致性。**

- **强项**：信息架构与面板文案质量高（MCP 白名单、设置面板接近无瑕疵）；SMS 流程产品化程度好（掩码、倒计时、双向返回）；把设计约束写给管理员的文档意识好（fail-closed、策略收窄边界）；i18n 覆盖完整度高（reauth 13/13 键、注册/资料/设置全过，未发现漏翻）。
- **Top 5 最值得优先修复**：
  1. 错误文案泄露 UUID（全站模式性缺陷，伤害用户信任与专业感）；
  2. Client App 创建静默失败（用户无法自助恢复，疑似 bug）；
  3. 一次性 secret 的 toast 呈现（数据丢失风险，站内已有模式未复用）；
  4. 表单错误零 a11y 关联（全站性，屏幕阅读器用户失去错误信息）；
  5. 密码可见性按钮键盘不可达（安全相关功能被排除在键盘流外）。
- **修复策略建议以「模式收敛」为主**：错误文案走统一的用户导向映射层（UUID 只进日志）、表单错误统一带 aria 关联、敏感信息复用既有模态+复制模式——三件事均为全站模式级修复，性价比最高。
