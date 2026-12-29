# 合规适配（用户协议 / 隐私政策 / 账户注销）用户故事

> 角色定义见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)。

> 业务规则的唯一定义点是 PRD §4：[docs/prd/core/legal-consent-account-deletion.md](/docs/prd/core/legal-consent-account-deletion.md)。

> 适用范围：US-RU-011 / US-RU-012 / US-RU-015 描述的同意交互仅在本 Realm 的协议同意开关**开启**时适用；开关关闭（内部部署模式，见 US-RA-022 / PRD「租户级开关规则」）时，这些交互不出现且闸门不生效。

---

## 普通用户（Regular User）

### 故事 11：注册时同意用户协议与隐私政策 [US-RU-011]

**优先级**: P0

**【用户故事】**
**作为**：普通用户（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在注册时阅读并同意所属 Realm 当前生效的用户协议与隐私政策
**从而**：在知情前提下获得系统访问权限，满足合规要求

**【验收标准】**

**场景 1：勾选同意并继续注册**
```gherkin
Given Realm realm-1 已开启注册
And 存在当前生效的用户协议与隐私政策
When 用户填写注册信息并勾选"我已阅读并同意《用户协议》与《隐私政策》"
And 提交注册
Then 注册流程按现有注册规则继续
And 系统记录该用户已同意当前协议版本
And 《用户协议》《隐私政策》为可点击查看的链接
```

**场景 2：未勾选同意阻止注册**
```gherkin
Given 用户在注册页面
When 未勾选同意复选框就提交注册
Then 系统提示"请阅读并同意用户协议与隐私政策"
And 注册不继续
```

**场景 3：协议链接可查看**
```gherkin
Given 用户在注册页面
When 点击《用户协议》或《隐私政策》链接
Then 在新页面或弹层展示所属 Realm 当前生效的协议全文
```

---

### 故事 12：协议更新后重新同意 [US-RU-012]

**优先级**: P0

**【用户故事】**
**作为**：普通用户（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：当所属 Realm 的用户协议或隐私政策更新后，能再次知情并选择是否继续同意
**从而**：保证我的同意始终针对最新条款，满足"知情同意"合规要求

**【验收标准】**

**场景 1：协议更新后登录触发重新同意**
```gherkin
Given 用户此前已同意旧版本协议
And 所属 Realm 的协议发布了新版本
When 用户登录或访问受保护功能
Then 系统提示协议已更新并展示新版本内容
And 用户可选择同意或拒绝
```

**场景 2：同意新版本后继续使用**
```gherkin
Given 用户处于协议更新提示中
When 用户勾选同意新版本并确认
Then 系统记录用户对新版本的同意
And 用户继续正常使用
```

**场景 3：拒绝新版本**
```gherkin
Given 用户处于协议更新提示中
When 用户拒绝同意新版本
Then 用户无法继续使用需要同意的核心功能
And 系统提供退出登录入口与注销账户入口
```

**场景 4：已同意最新版不重复提示**
```gherkin
Given 用户已同意当前最新版本协议
When 用户登录或访问功能
Then 不再弹出协议更新提示
```

**场景 5：更新对已登录用户的影响**
```gherkin
Given 用户已登录且正在使用系统
And 所属 Realm 协议发布了新版本
When 用户后续访问需要同意的核心功能
Then 系统提示协议已更新并要求重新同意
And 用户当前进行中的非核心操作不被强制中断
```

---

### 故事 13：查看当前生效的用户协议与隐私政策 [US-RU-013]

**优先级**: P1

**【用户故事】**
**作为**：普通用户（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：随时查看所属 Realm 当前生效的用户协议与隐私政策，并能识别其版本
**从而**：了解我已同意的条款内容及其版本

**【验收标准】**

**场景 1：查看用户协议**
```gherkin
Given 用户已登录
When 用户从个人中心进入"用户协议"页面
Then 展示所属 Realm 当前生效的用户协议全文
```

**场景 2：查看隐私政策**
```gherkin
Given 用户已登录
When 用户进入"隐私政策"页面
Then 展示所属 Realm 当前生效的隐私政策全文
```

**场景 3：注册/登录前可查看公开协议**
```gherkin
Given 用户未登录
When 用户访问某 Realm 的协议公开页
Then 展示该 Realm 当前生效的协议全文
```

**场景 4：协议展示版本与生效信息**
```gherkin
Given Realm 当前生效某版本用户协议
When 用户查看用户协议
Then 展示协议全文
And 展示该版本的版本标识与生效日期
```

---

### 故事 14：自助注销账户（软删除） [US-RU-014]

**优先级**: P0

**【用户故事】**
**作为**：普通用户（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：能够自助注销我的账户，且注销后我的个人身份信息不再被识别
**从而**：行使被遗忘权，同时账户以软删除方式保留合规与审计必要的数据

**【验收标准】**

**场景 1：注销成功**
```gherkin
Given 用户已登录
When 用户从个人中心进入"注销账户"
And 完成二次确认
Then 账户进入注销态，无法再登录
And 当前所有登录会话立即失效
And 用户的个人身份信息（邮箱、昵称、密码等）被匿名化、不再可识别
And 系统保留账户骨架与合规/审计必要的最小数据
And 生效中的订阅被联动取消
And 注销操作被记录到审计日志
```

**场景 2：注销需二次确认**
```gherkin
Given 用户在注销账户页面
When 未完成二次确认就尝试提交
Then 系统要求完成确认，阻止误操作
```

**场景 3：注销后原凭证无法登录**
```gherkin
Given 用户账户已注销
When 用户使用原邮箱与密码尝试登录
Then 登录被拒绝
And 系统采用与密码错误/账号禁用相同的防枚举统一文案（"email not verified or account not active"），不单独暴露注销态（见 [docs/prd/core/legal-consent-account-deletion.md](/docs/prd/core/legal-consent-account-deletion.md) §4.1、[docs/prd/core/users.md](/docs/prd/core/users.md) §4.1）
```

**场景 4：注销不可逆**
```gherkin
Given 用户账户已注销
When 用户希望恢复账户
Then 系统不支持自助恢复（无宽限期）
```

**【备注】**
- 关联数据处理：注销时立即失效所有会话与已签发 Token、解绑 OAuth 第三方账号绑定、清除 TOTP 二次认证配置、联动取消生效中的订阅。
- 一次性购买（如积分包等）已交付的不予退款，注销不触发退款。
- 注销后该邮箱能否重新注册，属跨域待确认项，不在本故事验收内固定。

---

### 故事 15：登录时确认同意用户协议与隐私政策 [US-RU-015]

**优先级**: P0

**【用户故事】**
**作为**：普通用户（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：登录时通过界面选项确认我同意所属 Realm 当前生效的用户协议与隐私政策
**从而**：每次登录都重新确认同意当前条款，满足合规对持续知情同意的要求

**【验收标准】**

**场景 1：登录即表示同意**
```gherkin
Given 登录页面展示"登录即表示同意《用户协议》《隐私政策》"的选项与可查看链接
And 用户已注册并完成邮箱验证
When 用户输入正确的邮箱与密码并提交登录
Then 登录成功
And 系统记录用户对当前生效协议版本的同意
```

**场景 2：协议已更新需重新确认**
```gherkin
Given 用户此前已同意旧版本协议
And 所属 Realm 发布了新版本
When 用户通过普通凭据或 Realm LDAP 登录
Then 系统提示协议已更新并展示新版本
And 用户需确认同意新版本后才能继续登录或使用核心功能
```

**场景 3：协议链接可查看**
```gherkin
Given 用户在登录页面
When 点击《用户协议》或《隐私政策》链接
Then 在新页面或弹层展示所属 Realm 当前生效的协议全文
```

**场景 4：社交登录直登入口不弹同意确认（视为同意）**
```gherkin
Given 用户此前未同意过协议或协议已更新到新版本
And 用户使用免重定向的社交登录入口（Google 一键登录、Apple 原生登录、微信直登或 Provider 回调直登）
When 用户完成社交登录
Then 登录直接成功、正常进入应用，不出现协议确认弹层或受限会话提示
And 系统在后台按当前生效版本记录该用户的同意（来源标记为社交入口）
```

**场景 5：跳转式社交登录前先确认协议**
```gherkin
Given 用户此前未同意过协议或协议已更新到新版本
And 用户在登录页点击跳转式第三方登录按钮（如 Google、GitHub）
Then 登录页在跳转到第三方前展示当前生效的协议摘要与确认选项
When 用户确认后完成跳转登录
Then 登录成功，系统记录该用户的同意
```

**场景 6：组织企业登录免交互式补签**
```gherkin
Given Realm 开启协议功能，用户尚未同意当前生效的协议版本
When 用户通过组织 SAML 或组织 LDAP 完成登录及适用的二因素验证
Then 用户直接返回应用，无需另行确认协议
And 系统只记录缺失或过期的协议版本，审计来源为 enterprise_login
And 仅通过 SCIM 预创建账号或未完成验证时不产生同意记录
```

---

## 域管理员（Realm Admin）

### 故事 19：管理本 Realm 的用户协议与隐私政策 [US-RA-019]

**优先级**: P1

**【用户故事】**
**作为**：域管理员（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：查看与编辑本 Realm 的用户协议与隐私政策（覆盖平台默认模板），并管理其版本
**从而**：为本 Realm 的用户提供符合自身业务的合规条款，且条款更新可追溯

**【验收标准】**

**场景 1：查看本 Realm 当前协议**
```gherkin
Given Realm Admin 已登录
When 进入 Settings 的协议管理 Tab
Then 展示本 Realm 当前生效的用户协议与隐私政策
And 标识当前展示的是"平台默认模板"还是"本 Realm 自定义"
```

**场景 2：编辑并发布自定义协议**
```gherkin
Given Realm Admin 在协议管理 Tab
When 编辑用户协议或隐私政策文本并保存发布
Then 本 Realm 生效文本切换为该自定义版本
And 发布构成一次版本变更，已同意旧版的用户需重新同意
```

**场景 3：回退到平台默认模板**
```gherkin
Given Realm Admin 已设置自定义协议
When 选择清除自定义并回退默认
Then 本 Realm 生效文本恢复为平台默认模板
And 视为版本变更，触发用户重新同意
```

**场景 4：跨 Realm 隔离**
```gherkin
Given Realm A 的 Realm Admin
When 尝试查看或编辑 Realm B 的协议
Then 操作被拒绝
```

**场景 5：协议版本变更被审计**
```gherkin
Given Realm Admin 发布或回退协议
When 操作完成
Then 该变更记录到本 Realm 审计日志
```

**场景 6：发布产生新版本并留存历史**
```gherkin
Given Realm Admin 编辑协议并发布
When 发布完成
Then 产生新的协议版本
And 历史版本被保留可查
And 已同意旧版的用户需重新同意
```

**场景 7：平台默认模板更新触发未覆盖 Realm 重新同意**
```gherkin
Given 某 Realm 未自定义协议，使用平台默认模板
And 平台默认模板更新为新版本
When 该 Realm 用户下次登录或访问核心功能
Then 被提示协议已更新，需重新同意
```

**场景 8：协议外部链接承载模式**
```gherkin
Given Realm Admin 在协议管理 Tab
When 为用户协议或隐私政策选择「外部链接」模式，填入合法 HTTP(S) URL 并发布
Then 该协议在注册、登录、重新同意与个人中心入口以新标签页打开配置 URL
And 另一份协议可保持「站内全文」模式（两份协议允许混合使用不同模式）
And 非法 URL 或超过 2048 字符的链接被拒绝保存
And 模式切换构成版本变更并触发重新同意，发布沿用版本同意与审计机制
```

### 故事 22：内部部署——关闭与重新开启协议同意 [US-RA-022]

**优先级**: P1

**【用户故事】**
**作为**：域管理员（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：关闭本 Realm 的用户协议与隐私政策同意要求（并在需要时重新开启）
**从而**：内部部署（员工/内部系统账号）不被无关的对外合规条款打扰，同时保留随时恢复合规收集的能力

**【验收标准】**

**场景 1：开关默认开启**
```gherkin
Given 某 Realm 从未配置过协议同意开关
When 任何用户注册或登录
Then 行为与开关引入前完全一致（注册须勾选同意、登录受同意闸门约束）
```

**场景 2：关闭开关后注册不再要求同意**
```gherkin
Given Realm Admin 在 Settings 协议 Tab 将"要求协议同意"开关关闭
When 新用户访问注册页
Then 注册表单不展示同意勾选框与协议链接
And 提交注册不产生任何同意记录
```

**场景 3：关闭开关后登录不被闸门拦截**
```gherkin
Given 本 Realm 的协议同意开关已关闭
And 某用户的同意记录缺失或已过期
When 该用户以任意登录入口登录
Then 不出现同意声明或重新同意视图，直接签发完整会话
And `consent/status` 不报告待重新同意项（已登录轮询不弹窗）
```

**场景 4：关闭期间数据保留**
```gherkin
Given 本 Realm 存在历史同意记录、审计事件与已发布协议版本
When Realm Admin 关闭开关
Then 上述数据全部保留
And 协议草稿/发布/回退管理仍可操作（供重开后生效）
```

**场景 5：重新开启后自然补同意**
```gherkin
Given 某用户在开关关闭期间注册（无同意记录）
When Realm Admin 重新开启开关后该用户首次登录
Then 登录被同意闸门拦截，要求其同意当前生效协议
And 同意后方可获得完整会话
And 不存在任何批量"视为已同意"的回填
```

**场景 6：开关变更可审计**
```gherkin
Given Realm Admin 切换协议同意开关
When 切换完成
Then 本 Realm 审计日志记录 `legal_consent_config.update` 事件
```

**场景 7：第三方应用授权同意不受影响**
```gherkin
Given 本 Realm 的协议同意开关已关闭
When 用户通过第三方应用发起 OAuth 授权
Then 授权同意页（scope 同意）行为不变
```
