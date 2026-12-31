# 自助开通 Welcome 邮件用户故事

> 角色定义见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)
> 与既有 `US-SR-001`~`US-SR-005`（[core/realm-create.md](realm-create.md)）的关系见本文末“与既有故事的关系”。

> 业务规则的唯一定义点是 PRD「业务规则与状态」：[docs/prd/core/realm-settings.md](/docs/prd/core/realm-settings.md)。

## 用户故事

### 故事 1：自助开通成功后收到可回复的 welcome 邮件 [US-WE-001]

**【用户故事】**
**作为**：刚通过自助开通注册的新 realm-admin（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md) persona 别名表）
**我希望**：开通成功后在注册邮箱收到一封 welcome 邮件，告诉我 realm 已就绪、管理控制台入口在哪里，并且可以直接回复联系平台运营者
**从而**：不必自己翻找文档就知道下一步从哪里开始，遇到问题也有明确的求助渠道

**【验收标准】**

> 验收标准只描述用户动作与可见结果，不写 API 路径、数据表、字段变更、技术实现步骤。
> 开关、回复邮箱与发送规则的唯一定义点见 PRD `docs/prd/core/realm-settings.md`「业务规则与状态」中「自助开通 welcome 邮件」小节。

**场景 1：开关开启且已配置回复邮箱时收到可回复的 welcome 邮件**
```gherkin
Given 平台自助开通开关与 welcome 邮件开关均已开启
And 平台已配置可用的邮件服务与运营者回复邮箱
When 我作为未登录访客在公开注册页面填写信息并成功开通 realm
Then 我的注册邮箱收到一封 welcome 邮件，语言与我开通时的界面语言一致（英文或中文）
And 邮件包含我的 realm 标识、管理控制台入口与快速上手指引
And 邮件的 Reply-To 为运营者回复邮箱，正文也给出该联系邮箱
```

**场景 2：开关关闭时不发送**
```gherkin
Given 平台自助开通开关已开启
And welcome 邮件开关已关闭
When 我作为未登录访客成功开通 realm
Then 我立即进入新 realm 的管理控制台，开通流程不因 welcome 邮件开关关闭而出现额外步骤或错误
And 我的注册邮箱不会收到 welcome 邮件
```

**场景 3：邮件发送失败不影响开通**
```gherkin
Given welcome 邮件开关已开启
And 平台邮件服务当前不可用（发送必然失败）
When 我作为未登录访客提交注册
Then 开通成功，我照常获得会话并进入新 realm 的管理控制台
And 页面不出现任何与邮件相关的错误
```

**场景 4：未配置回复邮箱时邮件不带 Reply-To**
```gherkin
Given welcome 邮件开关已开启且平台邮件服务可用
And 平台未配置运营者回复邮箱
When 我作为未登录访客成功开通 realm
Then 我的注册邮箱收到 welcome 邮件
And 邮件不带 Reply-To 头
```

---

### 故事 2：管理员配置 welcome 邮件开关与回复邮箱 [US-WE-002]

**【用户故事】**
**作为**：Admin Realm 管理员（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在管理后台开启或关闭自助开通后的 welcome 邮件，并设置供注册者回复的联系邮箱
**从而**：控制是否向新开通的 realm 管理员发送这封邮件，并保证他们回复时能联系到我们

**【验收标准】**

**场景 1：关闭开关后持久化为关闭**
```gherkin
Given 我是 Admin Realm 管理员，拥有设置管理权限
When 我在平台设置页关闭「开通成功后发送欢迎邮件」并保存
Then 保存成功
And 我重新打开该页面时，开关显示为关闭
```

**场景 2：重新开启后持久化为开启**
```gherkin
Given 我是 Admin Realm 管理员，拥有设置管理权限
And welcome 邮件开关当前为关闭
When 我开启「开通成功后发送欢迎邮件」并保存
Then 保存成功
And 我重新打开该页面时，开关显示为开启
```

**场景 3：无设置管理权限时无法修改**
```gherkin
Given 我是 admin realm 的账号，但不持有设置管理权限
When 我尝试修改 welcome 邮件开关或回复邮箱
Then 修改被拒绝，配置保持不变
```

**场景 4：设置回复邮箱后持久化**
```gherkin
Given 我是 Admin Realm 管理员，拥有设置管理权限
When 我填写运营者回复邮箱并保存
Then 保存成功
And 我重新打开该页面时，回复邮箱显示为我填写的地址
```

**场景 5：清空回复邮箱后不再生效**
```gherkin
Given 我是 Admin Realm 管理员，拥有设置管理权限
And 已配置运营者回复邮箱
When 我清空回复邮箱并保存
Then 保存成功
And 我重新打开该页面时，回复邮箱为空
```

**场景 6：格式错误的回复邮箱被拒**
```gherkin
Given 我是 Admin Realm 管理员，拥有设置管理权限
When 我填入格式错误的邮箱地址并保存
Then 保存被拒绝并提示邮箱格式错误
And 原有配置保持不变
```

---

## 与既有故事的关系

- **承接 `US-SR-001` / `US-SR-002`（自助开通）**：US-WE-001 只在「开通成功」之后增加一封 best-effort 的邮件，不改变开通与直达控制台的行为本身。
- **与 `US-SR-004`（平台自助开通开关控制）并列**：welcome 邮件开关与平台自助开通开关同在 admin realm 的平台设置页签，相互独立；US-WE-002 的范围仅限 welcome 邮件配置。
- **与 `US-RA-013` / `US-RA-015`（邮件服务配置与前置验证）的关系**：welcome 邮件复用 admin realm 的邮件服务配置；welcome 开关的开启不以邮件服务已配置为前提（见 PRD `docs/prd/core/realm-settings.md`「业务规则与状态」）。
