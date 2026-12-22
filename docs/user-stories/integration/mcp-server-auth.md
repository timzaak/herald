# MCP Server Auth（外部 MCP server 授权服务器）用户故事

> 角色定义见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)

## 用户故事

### 故事 1：登记外部 MCP server 的授权白名单 [US-MSA-001]

**优先级**: P0

**【用户故事】**
**作为**：Realm Admin（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在管理台为本租户登记可信的外部 MCP server（资源地址及其许可范围列表），并可随时维护
**从而**：让本租户用户能够用 Herald 账号授权访问这些外部 server，同时把第三方授权面控制在我显式登记的范围内

**【验收标准】**

> 验收标准只描述用户动作与可见结果，不写 API 路径、数据表、字段变更、技术实现步骤。

**场景 1：添加白名单条目**
```gherkin
Given 我持有本租户的设置管理权限
And 管理台设置页提供外部 MCP server 授权配置区块
When 我添加一个条目，填写该 server 的资源地址与展示名，并录入其许可范围列表
Then 条目保存成功并出现在本租户的条目列表中
And 该条目立即可用于本租户的授权流程
```

**场景 2：许可范围列表默认为空**
```gherkin
Given 我添加条目时未录入任何许可范围
Then 条目保存成功
And 该条目处于最严格状态：本租户用户对该 server 的任何授权请求（无论是否携带许可范围）都被拒绝
And 我为该条目录入许可范围后，授权方可按新的范围列表进行
```

**场景 3：非法资源地址被拒绝**
```gherkin
Given 我持有设置管理权限
When 我添加条目时填写的资源地址不是合法的 https 地址，或与本租户已有条目重复
Then 保存被拒绝并显示明确的错误提示
And 列表不发生变化
```

**场景 4：无管理权限不能维护白名单**
```gherkin
Given 我是不持有设置管理权限的本租户用户
When 我尝试查看或维护外部 MCP server 授权条目
Then 相应管理入口对我不可见或操作被拒绝
And 本租户的授权流程不因该操作发生任何变化
```

**场景 5：编辑条目的许可范围**
```gherkin
Given 本租户已有一个启用中的外部 MCP server 条目
And 我持有设置管理权限
When 我修改该条目的许可范围列表并保存
Then 新的授权请求按修改后的范围列表裁决
And 修改前已完成的授权不立即失效，最迟在下一次凭证续期时按新列表复核
```

---

### 故事 2：启用与停用外部 MCP server 接入 [US-MSA-002]

**优先级**: P0

**【用户故事】**
**作为**：Realm Admin（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：按条目粒度启用、停用或删除外部 MCP server 的授权接入
**从而**：在出现风险或需求变化时，统一切断或恢复本租户用户对某个外部 server 的授权渠道

**【验收标准】**

**场景 1：停用条目切断新授权与续期**
```gherkin
Given 本租户有一个启用中的外部 MCP server 条目
And 已有用户完成了对该 server 的授权
When 我停用该条目
Then 本租户用户对该 server 的新授权请求立即被拒绝
And 已发凭证的续期请求立即被拒绝
And 存量访问凭证最迟在其单个短有效期耗尽后失效
And 其他条目与其他租户的授权不受影响
```

**场景 2：重新启用不恢复既有授权**
```gherkin
Given 某外部 MCP server 条目曾被停用
And 停用前已有用户完成授权
When 我重新启用该条目
Then 本租户用户可以对该 server 发起新的授权
And 停用前的既有授权与续期不因此恢复，用户须重新完成授权
```

**场景 3：删除条目**
```gherkin
Given 本租户有一个外部 MCP server 条目
And 我持有设置管理权限
When 我删除该条目并完成二次确认
Then 该资源从本租户白名单中移除
And 其效果与停用一致：新授权与续期立即被拒绝
```

**场景 4：无管理权限不能停用**
```gherkin
Given 我只持有查看类权限，不持有设置管理权限
When 我尝试停用或删除某个外部 MCP server 条目
Then 操作被拒绝
And 该条目保持原有状态，授权流程不受影响
```

---

### 故事 3：在 AI 客户端中经 Herald 授权外部 MCP server [US-MSA-003]

**优先级**: P0

**【用户故事】**
**作为**：Regular User（详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：在我的 AI 客户端（如 Claude Code、ChatGPT 类客户端）里只填入外部 MCP server 的地址，用我的 Herald 账号完成一次浏览器授权
**从而**：无需为该 server 单独注册账号或分发凭证，AI 客户端就能以我的身份访问它，且我始终知道自己在批准什么

**【验收标准】**

**场景 1：零注册首次授权成功**
```gherkin
Given 我是某租户的 Herald 用户
And 租户管理员已将该外部 MCP server 登记为启用中的白名单条目
And 我在 AI 客户端中只填入了该 server 的服务地址
When AI 客户端发起连接
Then 客户端自动完成服务发现与自身身份自证，全程无需我注册或补填任何凭证
And 客户端引导我到 Herald 浏览器页面完成登录
And 登录后我看到授权确认页，展示发起授权的客户端身份与目标外部 server
And 我批准后返回客户端，连接成功并可以使用该 server 提供的能力
```

**场景 2：同范围再次授权免确认**
```gherkin
Given 我此前已批准某客户端对某外部 server 的授权
And 本次请求的资源与许可范围未超出我已批准的范围
When 该客户端再次发起同样的授权
Then 我完成登录后不再看到授权确认页，直接返回客户端完成连接
```

**场景 3：扩大授权范围须重新确认**
```gherkin
Given 我此前已批准某客户端对某外部 server 的授权
When 该客户端再次发起授权，但请求了新的资源或更大的许可范围
Then Herald 再次向我展示授权确认页，呈现本次请求的范围差异
And 我批准后新范围生效，我拒绝则本次连接无法建立
```

**场景 4：拒绝授权**
```gherkin
Given AI 客户端已拉起 Herald 浏览器授权确认页
When 我选择拒绝
Then 客户端收到明确的授权拒绝结果
And 该客户端无法以我的身份访问目标外部 server
```

**场景 5：长会话不断线**
```gherkin
Given 我已完成对某外部 MCP server 的授权并正常使用
And 使用时长超过访问凭证的单次有效期
And 会话仍在允许续期的有效上限内
When AI 客户端在后台自动续期凭证
Then 连接保持可用
And 我无需重新完成浏览器授权
```

**场景 6：授权被切断后的表现**
```gherkin
Given 我对某外部 MCP server 的授权仍在使用中
And 租户管理员停用了该 server 的白名单条目（或我的账号被禁用、强制下线）
When AI 客户端继续访问该 server
Then 访问在存量访问凭证耗尽后失败
And 续期请求被拒绝，客户端引导我重新完成浏览器授权
```

**场景 7：租户未登记该 server**
```gherkin
Given 我所属租户没有登记某个外部 MCP server（或其条目处于停用状态）
When 我的 AI 客户端对该 server 发起授权
Then 授权被拒绝并返回客户端可识别的错误
And 不签发任何凭证
```

---

### 故事 4：把我的 MCP server 的用户授权交给 Herald [US-MSA-004]

**优先级**: P1

**【用户故事】**
**作为**：第三方应用开发者（外部 MCP server 运营方，详见 [docs/user-stories/_roles.md](/docs/user-stories/_roles.md)）
**我希望**：按官方接入指引，把我的 MCP server 的受保护资源元数据指向 Herald 的租户级授权服务器地址，并在本地验证 Herald 签发的访问凭证
**从而**：我的 server 的用户复用 Herald 账号完成授权，我不必自建账号体系与授权服务器

**【验收标准】**

**场景 1：按指引完成接入并全链路可用**
```gherkin
Given 我的 MCP server 已按官方接入指引发布受保护资源元数据，并把目标租户的 Herald 授权服务器地址列入其授权服务器声明
And 该租户管理员已把我的 server 资源地址登记为启用中的白名单条目
When 该租户的一名用户在真实 AI 客户端中填入我的 server 地址并发起连接
Then 用户经 Herald 完成登录与授权确认
And 我的 server 收到的访问凭证可在本地通过 Herald 公开的验签公钥完成验证，且凭证受众与我的 server 相匹配
And 用户成功调用我的 server 提供的能力
```

**场景 2：验签公钥轮换不影响验证**
```gherkin
Given 我的 server 已按指引配置了对 Herald 验签公钥的信任
When Herald 轮换签名密钥
Then 轮换后新签发的凭证在我的 server 仍可正常本地验证
And 重叠期内轮换前签发的存量凭证仍可验证
```

**场景 3：未获信任的凭证被我的 server 拒绝**
```gherkin
Given 我的 server 收到一个凭证
When 该凭证经验签或受众校验不通过（非 Herald 签发、受众指向其他资源、或已过期）
Then 我的 server 拒绝该请求
And 不返回任何受保护数据
```

---

## 相关文档

- **PRD**: [docs/prd/integration/mcp-server-auth.md](/docs/prd/integration/mcp-server-auth.md)
- **已发布基线**: [docs/prd/integration/mcp-server.md](/docs/prd/integration/mcp-server.md)（自有 MCP server）、[docs/prd/auth/oauth.md](/docs/prd/auth/oauth.md)（授权服务器与同意页基线）
