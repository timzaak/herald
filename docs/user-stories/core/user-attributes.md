# 用户属性（User Attributes）用户故事

> 角色定义以 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md) 为准。
> 业务规则的唯一定义点是 PRD §4：[docs/prd/core/user-attributes.md](/docs/prd/core/user-attributes.md)。

## 用户故事

### 故事 1：Realm 管理员声明自定义用户属性 [US-UA-001]

**优先级**: P0

**【用户故事】**
**作为**：Realm Admin（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在本 Realm 配置中声明自定义用户属性（名称、显示名、校验规则、是否多值、是否允许用户自助编辑、是否对第三方可见）
**从而**：本 Realm 的用户数据能按业务结构化管理，且每条属性都有明确的校验与可见性边界

**【验收标准】**

**场景 1：成功声明属性**
```gherkin
Given Realm Admin 已进入本 Realm 的用户属性配置页
When 填写属性名称 plan、显示名「套餐」、校验为枚举（free/pro）、单值、不允许自助编辑、不对第三方可见，并保存
Then 配置页列表出现该属性定义，且该属性可立即用于本 Realm 的用户数据维护
```

**场景 2：属性名非法被拒绝**
```gherkin
Given Realm Admin 在用户属性配置页
When 填写的属性名称包含字母、数字、点、下划线、连字符以外的字符（如 plan:x）
Then 保存被拒绝，提示属性名称的合法字符规则
```

**场景 3：与保留名同名被拒绝**
```gherkin
Given 属性名不得与保留名同名：内置用户字段（如 email、nickname、phone）、OIDC/JWT 标准 claim 名、系统可签发的身份 claim 名（比较不区分大小写）
When Realm Admin 声明同名属性 email（或其大小写变体如 Email）
Then 保存被拒绝，提示与保留名冲突
```

**场景 4：收窄校验与存量值冲突被拒绝**
```gherkin
Given 属性 plan 已声明，枚举为 free/pro/enterprise，且有用户的值为 enterprise
When Realm Admin 将枚举收窄为 free/pro 并保存
Then 保存被拒绝，提示存在不满足新校验的存量值及其数量
```

### 故事 2：管理员为用户维护属性值 [US-UA-002]

**优先级**: P0

**【用户故事】**
**作为**：Realm Admin（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在管理后台编辑用户时，按本 Realm 的属性声明填写该用户的属性值
**从而**：不需要开发介入即可维护用户的业务画像（套餐、等级、标签等）

**【验收标准】**

**场景 1：按声明渲染表单并成功保存**
```gherkin
Given 本 Realm 已声明属性 plan（显示名「套餐」，枚举 free/pro）和 tags（显示名「标签」，多值）
When 拥有用户管理权限的管理员打开某用户的编辑界面
Then 界面出现「套餐」单选控件与「标签」多值输入控件，保存合法值后用户详情展示这些属性值
```

**场景 2：声明外的枚举值无法保存**
```gherkin
Given 本 Realm 已声明属性 plan（枚举 free/pro）
When 管理员在编辑界面打开 plan 的选择控件
Then 控件仅提供 free 与 pro 两个声明内选项，声明外的值无法输入
And 绕过控件经接口途径提交声明外的枚举值时，写入被拒绝并按字段返回枚举校验失败
```

**场景 3：未声明属性写入被明确拒绝**
```gherkin
Given 本 Realm 未声明属性 department
When 管理员经接口途径为用户写入 department=dev
Then 写入被拒绝，错误信息指明属性名 department 未声明，需先在属性配置中声明
```

### 故事 3：第三方后端通过 SDK 读写用户属性 [US-UA-003]

**优先级**: P0

**【用户故事】**
**作为**：Third-Party App（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：通过 Herald SDK 在我自己的后端读写我应用用户的自定义属性
**从而**：无需自建用户扩展字段表即可管理用户画像

**【验收标准】**

**场景 1：读取用户属性**
```gherkin
Given 某用户的 plan 值为 pro，且调用方持有本 Realm 的用户查看权限
When 第三方后端通过 SDK 查询该用户
Then 返回结果包含全部已声明属性及其值（无论是否标记第三方可见）
```

**场景 2：写入合法属性值**
```gherkin
Given 本 Realm 已声明属性 plan（枚举 free/pro）
And 调用方持有本 Realm 的用户管理权限（SDK 写入复用用户管理权限面）
When 第三方后端通过 SDK 将该用户的 plan 更新为 pro
Then 更新成功，后续读取返回 plan=pro
```

**场景 3：写入未声明属性被拒绝**
```gherkin
Given 本 Realm 未声明属性 internal_score
And 调用方持有本 Realm 的用户管理权限
When 第三方后端通过 SDK 写入 internal_score=99
Then 写入被拒绝，错误信息指明属性名 internal_score 未声明；系统不静默丢弃、不返回假成功
```

### 故事 4：第三方应用从登录凭证获取可见属性 [US-UA-004]

**优先级**: P0

**【用户故事】**
**作为**：Third-Party App（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：用户完成 OIDC 登录后，从身份令牌或用户信息端点拿到标记为第三方可见的属性
**从而**：终端应用无需额外后端调用即可获得用户画像做个性化展示

**【验收标准】**

**场景 1：可见属性进入令牌与用户信息**
```gherkin
Given 本 Realm 已声明属性 plan（第三方可见 ✓）且某用户 plan=pro
When 第三方应用完成该用户的 OIDC 登录流程
Then 身份令牌与用户信息返回中出现属性 plan 及其值 pro
```

**场景 2：不可见属性不泄漏**
```gherkin
Given 本 Realm 已声明属性 internal_score（第三方可见 ✗，默认）且某用户有值
When 第三方应用完成该用户的 OIDC 登录并查看身份令牌与用户信息
Then 任何返回中都不出现 internal_score
```

### 故事 5：用户自助编辑属性 [US-UA-005]

**优先级**: P1

**【用户故事】**
**作为**：Regular User（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在个人资料页维护开放自助编辑的属性（如生日、公司）
**从而**：无需联系管理员即可保持自己的资料最新

**【验收标准】**

**场景 1：编辑自助编辑属性**
```gherkin
Given 本 Realm 已声明属性 birthday（自助编辑 ✓），用户已登录个人资料页
When 用户按声明表单填写 birthday 并保存合法值
Then 保存成功，个人资料页展示更新后的值，管理员在管理后台可见该值
```

**场景 2：校验失败提示**
```gherkin
Given 本 Realm 已声明属性 company（自助编辑 ✓，长度上限 50）
When 用户填写超长公司名并保存
Then 保存被拒绝，并在 company 字段旁提示长度校验失败
```

**场景 3：非自助编辑属性对用户不可见**
```gherkin
Given 本 Realm 已声明属性 internal_score（自助编辑 ✗）
When 用户打开个人资料页或通过用户侧能力查询自己的资料
Then internal_score 不出现在任何展示与返回中
```

### 故事 6：通过 agent 查询用户属性 [US-UA-006]

**优先级**: P2

**【用户故事】**
**作为**：Realm Admin（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：通过 AI agent（MCP）查询用户时能看到该用户的属性值
**从而**：用自然语言完成运营查询（如「查一下 plan 是 pro 的用户资料」）

**【验收标准】**

**场景 1：agent 查询返回属性**
```gherkin
Given 管理员已在 MCP 客户端完成授权，某用户已维护属性 plan=pro
When 管理员通过 agent 查询该用户
Then 查询结果包含已声明的属性 plan 及其值
```

**场景 2：未授权用户查询被拒绝**
```gherkin
Given 普通用户仅持有自己的资料查询能力
When 该用户通过 agent 尝试查询其他用户的属性
Then 查询被拒绝，不返回目标用户任何属性
```

**【备注】**
- 各故事的权限、可见性与声明生命周期规则见 PRD [docs/prd/core/user-attributes.md](/docs/prd/core/user-attributes.md) §4。
- 用户自助编辑的安全等级与昵称编辑一致（不要求 reauth）；如后续将属性用于高敏场景，可单独收紧。
- 自建用户 UI（custom-user-ui）直接调用用户侧属性端点，同样适用故事 5 的可见性语义（由服务端强制）；官方浏览器 SDK 不新增属性方法。
- 持用户查看权限的 SDK ext API 与 MCP 用户查询返回全部已声明属性（含「第三方可见 ✗」），见故事 3 场景 1 与故事 6；令牌与用户信息的收口见故事 4。
