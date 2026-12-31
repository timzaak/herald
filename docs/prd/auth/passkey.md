# Passkey 认证

## 概述与范围

Passkey（WebAuthn/FIDO2）作为用户认证能力，同时支持第一因素直接登录与密码登录后的第二因素验证，两种模式均为核心能力：Realm 管理员按 Realm 启用/禁用并可开启强制模式；用户注册多设备 Passkey、直接登录、作为第二因素、管理已注册设备；Passkey 不可用时回退密码/TOTP。第一因素登录支持 usernameless / conditional UI 的自动填充体验。核心能力：

- Realm 级别 Passkey 开关（管理员可启用/禁用）与强制 Passkey 模式（引导未注册用户注册，但保留回退）
- Realm 级别 Passkey 安全策略配置（用户验证要求、跨平台 authenticator 策略）
- 用户注册 Passkey（支持多设备、设备命名）、第一因素直接登录、第二因素验证、查看/重命名/删除已注册 Passkey
- 删除最后一个 Passkey 时的明确风险提示；Passkey 不可用时回退密码/TOTP；浏览器不支持 WebAuthn 时的降级显示
- 审计日志记录关键 Passkey 事件（注册、删除、登录、策略变更）

范围外：跨 Realm 共享 Passkey credential；企业级 attestation 验证与 MDS（Metadata Service）校验；管理员远程强制删除或锁定单个用户 Passkey（可通过用户管理重置账户的认证方式，但不单独管理 Passkey）；在未注册任何 Passkey 的设备上实现无用户名跨设备登录（依赖平台生态，应用层无法控制）；完全禁用密码/TOTP、仅允许 Passkey 的「纯无密码」模式（必须保留回退）；Passkey 专属恢复码机制（沿用 TOTP 备份恢复码作为通用回退）；短信/邮箱验证码作为 Passkey 失败后的专属回退通道；用户级 Passkey 自动过期策略；Realm 管理员的 Passkey 启用率与登录统计查询（不在当前能力内）。

前提依赖：用户认证系统（登录、会话管理和密码验证）；Realm 配置系统（存储 Realm 级别 Passkey 开关与策略）；Session 管理；TOTP 系统（Passkey 不可用时的回退认证方式，见 `docs/prd/auth/totp.md`）；后端采用经安全审计的纯 Rust WebAuthn RP 库完成 challenge 生成与 attestation/assertion 验证，不自行实现密码学验证；浏览器 Web Authentication API（前端创建/获取 credential）；生产环境 HTTPS（WebAuthn 规范强制要求）；多 RP 解析模型（默认使用部署环境 RP 配置；请求 Origin 命中某启用 Client App 的 `allowed_origins` 时以该 origin 为 RP；已生效的自定义域名优先于部署默认值）。

## 业务规则与状态

### 开关与模式

- **Realm 开关**：Realm 管理员可启用/禁用 Passkey 功能。禁用是全域硬关停：注册、第一因素登录、第二因素仪式与已注册凭证的自服务管理（列表/重命名/删除）一律拒绝（统一按不存在处理），已注册凭证即刻不可用于登录与二因素，用户回退密码/TOTP；credential 数据不因禁用被清除，重新启用后既有凭证恢复可用。登录二因素探测在 Realm 禁用时直接判定「无 passkey 第二因素」，密码/LDAP/验证码登录不受影响
- **强制 Passkey 模式**：强制模式下，未注册 Passkey 的用户下次登录时被引导注册，但系统必须保留密码/TOTP 回退入口，防止用户因设备或浏览器限制被锁定。该强制引导为前端读取 realm config 后的 UI 行为，后端不阻断登录（登录成功响应可携带引导信号供前端消费）

### 凭证与注册

- **多设备**：一个用户可拥有多个 Passkey credential。同一 credential ID 在 `(realm, user, rp_id, credential_id)` 组合内唯一——多 RP 模型下同一用户可在不同 RP 各持有独立的 credential，同 ID 可在不同 RP 下重复注册
- **设备命名**：注册成功后系统显示默认设备名（如「iCloud Keychain」「YubiKey」或浏览器提示的 authenticator 名称），用户可在管理页修改
- **删除**：删除单个 Passkey 后立即失效；删除最后一个 Passkey 前，系统必须明确提示用户将只能使用密码/TOTP 登录。该风险提示为前端职责：删除操作恒定无响应体返回，不携带「这是最后一个凭证」之类的后端风险信号（前端依据本地凭证列表长度在调用前完成提示与确认）
- **安全存储**：服务器仅存储 credential ID、公钥（COSE）、签名计数器、transports、aaguid、backup eligibility/state、设备昵称和元数据；私钥不得离开用户设备，也不得在服务端持久化
  - 已知限制：当前 RP 库不暴露 BE/BS（backup eligibility/state）标志，这两个字段恒为「否」，sync passkey 同步状态展示失真，待升级库或调整字段语义
  - 注册 UV 元数据边界：注册结果不暴露 UV 标志——`required` 策略的仪式成功时可由策略保证并记录 `user_verified=true`，`preferred` 时注册记录保留「否」（未知）；认证结果会返回实际 UV 并在使用凭据时更新该字段

### 验证与安全

- **回退**：Passkey 验证失败、浏览器不支持、用户取消或无可用的 Passkey 时，必须提供切换到密码登录的入口；若用户已启用 TOTP，密码登录后按现有 TOTP 流程继续
- **Challenge**：注册和认证流程中的 challenge 必须一次性使用且设置有效期（建议 5 分钟），验证成功后立即失效
- **速率限制**：Passkey 注册和认证接口应用与现有登录/认证接口一致的速率限制策略
- **用户验证策略**：Realm 可配置用户验证（User Verification）要求为 `preferred` 或 `required`；注册和认证流程按当前策略执行
- **跨平台 Authenticator**：Realm 可配置是否允许跨平台 authenticator（如 YubiKey、手机作为漫游 authenticator）；允许时注册 challenge 不限制 attachment，不允许时提示浏览器仅展示 platform authenticator。WebAuthn 的 `authenticatorAttachment` 是客户端选择提示，当前依赖库不在完成阶段暴露可供服务端硬拒绝的 attachment 证明
- **安全校验**：验证 origin 与 RP_ID 必须匹配当前 Client App、有效自定义域名或部署默认配置；第一因素与第二因素均按本次目标 Client App 限定 RP 解析；签名计数器递增校验防止 credential 克隆
- **二因素探测的失败语义**：密码/LDAP/邮箱验证码登录对「是否需要 passkey 第二因素」的探测，仅在部署配置类失败（RP 环境变量未设、查找故障）时容错为不提供 passkey；由请求 Origin 头触发的解析失败（未映射来源）失败关闭——用户在 realm 内持有任意 passkey 即要求完成仪式（仪式本身会拒绝该未配置来源），攻击者不能凭伪造 Origin 头让密码登录跳过第二因素
- **审计**：关键事件（注册成功、删除 credential、管理员变更 Passkey 策略、强制模式变更、Passkey 登录成功/失败）记录审计日志

### 关键状态与异常

- **Realm Passkey 未启用**：用户看不到 Passkey 注册入口和登录选项（前端按公开状态端点预判）；API 侧所有 Passkey 端点（含已注册凭证的登录与管理）一律按不存在处理
- **Realm 已启用，用户未注册**：登录页显示 Passkey 选项，用户选择后系统提示未找到可用 Passkey，并引导注册或切换密码登录
- **Realm 已启用，用户已注册**：登录页支持 conditional UI，用户可直接选择 Passkey 登录
- **强制模式，用户未注册**：登录成功后或登录流程中提示用户注册 Passkey，但允许跳过并使用密码/TOTP
- **浏览器不支持 WebAuthn**：自动隐藏 Passkey 入口，仅显示密码/TOTP 登录
- **Passkey 验证失败**：统一提示「Passkey 验证失败」，不暴露具体原因；提供重试和回退入口
- **Credential 被删除**：该 credential 不能再用于登录；若为用户最后一个 credential，下次登录不再显示 conditional UI 提示

## 功能与验收

- 用户可在支持的浏览器中完成 Passkey 注册、直接登录、作为第二因素登录的全流程；同一用户可在多个设备上注册 Passkey，并能在 Security 页面管理这些设备
- 当 Passkey 不可用时，用户可顺利回退到密码/TOTP 登录
- Realm 禁用 Passkey 后，注册与登录入口全部关闭，已注册用户的既有凭证同时停用（第一因素与第二因素），所有用户回退密码/TOTP 登录；重新启用后既有凭证恢复可用
- 强制模式下，未注册 Passkey 的用户被引导注册，但不会因无 Passkey 而被锁定
- 浏览器不支持 WebAuthn 时，登录页不显示 Passkey 选项且密码登录正常可用
- Passkey 验证失败时，系统提示统一且不暴露具体原因，同时提供重试和回退入口
- 第二因素验证任意一次失败即失效本次临时会话，用户需重新完成登录后再次进入二次验证（失败计数跨尝试累积，达到阈值后临时锁定；阈值与锁定时长与 TOTP 二次验证一致，窗口语义略有差异——Passkey 的计数窗口随每次失败顺延，TOTP 的窗口锚定于首次失败并在达阈值时重置）
- 页面入口：管理员通过 Settings → Security 页面管理 Passkey 开关、强制模式和安全策略；用户通过个人资料 → Security 页面管理 Passkey 设备（注册、查看、重命名、删除）；登录页提供 Passkey 登录入口并支持 conditional UI 自动填充；关键路径为注册（Add Passkey → 浏览器弹窗验证 → 设备名可改）、直接登录（conditional UI 或点击 Use Passkey）、第二因素（密码验证通过 → Passkey 验证）、管理设备（编辑名称或删除，删除最后一个时弹出风险提示）
- 异常提示：challenge 超时需重新发起；用户取消浏览器弹窗时不报错，保持页面可继续操作；网络异常时给出通用错误提示；强制模式未注册时登录后提示引导注册，保留跳过入口

## API 相关约束

- 接口能力范围：Passkey 注册 challenge 生成与完成、认证 challenge 生成与完成、已注册 Passkey 列表查询/重命名/删除、Realm 级别 Passkey 开关与策略配置；另有匿名公开状态端点返回 Realm `passkey` 配置的 `{ enabled, forceEnabled }`——登录页据此在调用任何 Passkey 端点前决定是否渲染入口，避免以「不存在」试探发现禁用
- 访问控制：Realm Admin 可操作 Realm 级别 Passkey 配置和统计；Regular User 仅可操作自身 Passkey 设置；Passkey 注册和管理操作需在已认证 Session 内进行；Passkey 注册（发起/完成）与删除必须先完成独立重新认证并消费单次 reauth 票据（reauth 机制见 `docs/prd/core/users.md`「业务规则与状态」），仅重命名不要求重新认证；Passkey 登录为未认证接口，需应用速率限制
- 数据边界：Passkey credential 数据按 realm 隔离；credential ID 在 `(realm, user, rp_id, credential_id)` 组合内唯一；响应中不返回公钥等敏感元数据
- 兼容性：接口设计需支持 usernameless（discoverable credential）和 non-discoverable credential 两种场景；前端需处理不同浏览器对 transports、user verification 的差异；RP 配置（RP_ID 与 RP_ORIGIN）按部署环境配置，不硬编码，作为未配置 Client App origin / 自定义域名时的默认 RP

## 参考资料

- 用户故事：US-PK-001～010（`docs/user-stories/auth/passkey.md`）
- 相关 PRD：`docs/prd/auth/totp.md`（TOTP 作为 Passkey 不可用时的回退认证方式）、`docs/prd/core/users.md`（reauth 机制）
- 角色定义：`docs/user-stories/_roles.md`
- 协议标准：WebAuthn / FIDO2 规范
