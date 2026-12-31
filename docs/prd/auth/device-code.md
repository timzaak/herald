# Device Code 登录

## 概述与范围

CLI 工具等输入受限的设备通过 RFC 8628 设备授权流完成登录：设备凭 `client_id` 换取 `device_code` 与 `user_code`，用户在 Herald 设备验证页面输入 `user_code`、登录并确认授权后，设备轮询领取令牌。核心能力：

- 设备授权请求与令牌轮询（RFC 8628 规定的全部端点、参数与错误码）
- Herald 前端设备验证页面（`/{realmId}/device` 路由）与 `verification_uri_complete` 支持（URL 中嵌入 user_code 自动预填）
- Device Code Grant 按 Client App 独立启用/禁用
- 设备验证 API：供第三方应用自定义验证流程
- 协议错误码全量支持：`authorization_pending`、`slow_down`、`expired_token`、`access_denied`，以及扩展错误码 `invalid_request`（已消费状态返回）

范围外：QR 码生成（CLI 工具可自行生成）；独立的 Device Flow 刷新协议（首次换取令牌复用浏览器 token family，响应包含可轮换 refresh_token，轮换与撤销规则沿用现有 OAuth 会话）；Scope 管理（与现有 OAuth 一致，系统无 OAuth scope 管理）；PKCE（Device Code Flow 不适用，RFC 8628 未要求）；标准授权码流程改造（本功能为独立 grant type，不影响现有流程）。

前提依赖：Client App 系统（client_id 与 Client App 配置模型）；Session Token 系统（令牌生成与验证）；临时状态存储（device_code 等状态）；用户认证系统（验证页面复用登录能力）；权限管理系统（RBAC 权限检查）。

## 业务规则与状态

### 设备授权流程

1. CLI 工具通过 `client_id` 请求 `device_code` 和 `user_code`
2. 响应包含 `verification_uri`、`verification_uri_complete`、`expires_in`（默认 900 秒）、`interval`（默认 5 秒）
3. 用户在 Herald 验证页面输入 `user_code`、登录、查看 Client App 名称并确认授权
4. CLI 工具以指定间隔轮询令牌，直至领取令牌或进入终态错误
5. 设备授权请求需验证 `client_id` 有效且 Client App 已启用 Device Code Grant；Realm Admin 可为每个 Client App 独立启用或禁用，默认禁用

### user_code 生成规则

- 8 字符，格式 `XXXX-XXXX`（4+4，连字符分隔）；base-20 编码，排除易混淆字符，有效字符 `B C D F G H J K M N P Q R S T V W X Y Z`（纯大写，无数字）
- 验证前自动将输入转为大写
- 生成时显式碰撞检查，冲突时重新生成，重试耗尽仍冲突则报错拒绝

### device_code 生命周期

- 高强度随机性（完全随机 UUID v4，不使用带时间戳前缀的变体），不可猜测或枚举
- 有效期默认 900 秒（15 分钟），到期自然过期，过期后查询返回 `expired_token`
- device_code 对用户不可见，仅用于后端令牌轮询；用户只接触 user_code 与验证页面
- 状态机（所有状态转换不可逆）：

```mermaid
stateDiagram-v2
    [*] --> pending: 生成
    pending --> verified: 验证 user_code
    verified --> authorized: 确认授权
    verified --> denied: 拒绝授权
    authorized --> consumed: CLI 领取令牌
```

- `pending`：初始状态，等待用户验证
- `verified`：用户输入 user_code 后的中间状态，此时已绑定用户
- `authorized`：用户确认授权后的状态，CLI 可领取令牌
- `denied`：用户拒绝授权的终态
- `consumed`：CLI 成功领取令牌后的终态，防止重复领取
- `expired`：非显式状态，由有效期自然过期表达

### Realm 隔离校验

- 所有端点（授权、验证、确认、轮询）均校验存储的 Realm 与请求路径 Realm 一致；不匹配时返回 `invalid_request`，且不消费已授权的 device code
- 会话认证端点（验证、确认）在此之上还有一层身份 Realm 守卫：登录身份所属 Realm 与路径 Realm 不一致时先行拒绝（不进入设备状态查询）；状态层校验对身份匹配但设备状态属于其他 Realm 的请求生效

### 幂等

- 同一用户重复验证同一 user_code：幂等返回 Client App 信息，不重复修改状态
- 不同用户尝试验证已被其他用户验证的 user_code：返回 `already_used` 错误

### 登录同意闸门

闸门规则见 `docs/prd/core/legal-consent-account-deletion.md`「业务规则与状态」的「登录即同意」。在本流程中的应用：

- confirm 的 approve（授权）转换在登录同意闸门之后执行：确认人同意缺失或版本过期时，不转入 authorized（设备状态停留在 verified），confirm 返回成功响应并携带 `consent_required: true` 与当前生效协议摘要；用户补全同意后重新 confirm 即可，无需重启设备流。deny（拒绝授权）不经闸门——不签发任何凭据
- 令牌轮询在签发点二次执行同一闸门（兜底 confirm 与轮询之间协议版本变更的窗口）：命中时返回 403 `consent_required`，不签发完整 token family；该次 device_code 已被消费，用户补全同意后需重新发起设备授权

### 轮询错误码

错误响应体携带 `error` 与 `error_description` 字段：

- `authorization_pending`：用户尚未完成授权（pending 或 verified），CLI 应继续轮询
- `slow_down`：轮询过快，CLI 应在当前间隔基础上增加 5 秒
- `expired_token`：device_code 已过期，需重新发起授权请求
- `access_denied`：用户拒绝授权（denied）。与 RFC 8628 的有意偏差：`authorization_pending`、`slow_down`、`expired_token` 均按 RFC 返回 400，而 `access_denied` 返回 **403 Forbidden**（错误码名与 RFC 一致；拒绝属授权终态，语义上更贴近 403，且已有测试锁定该行为）
- `invalid_request`：device_code 已被消费（consumed），不可重复领取令牌
- `consent_required`（403）：签发点登录同意闸门命中——确认人同意缺失或版本过期，本设备流终止；用户补全同意后需重新发起设备授权

## 功能与验收

- CLI 工具可完成完整的设备码认证流程（发起授权 → 用户验证页授权 → 轮询领取令牌）；管理员可配置 Device Code Grant；第三方可经设备验证 API 自定义验证页面；与现有授权码流程互不干扰
- 验证页面（`/{realmId}/device`）：8 字符输入框自动格式化为 `XXXX-XXXX`；显示请求授权的 Client App 名称和图标（如配置 icon_url）；已登录用户直接看到授权确认页，未登录用户先跳转 `/{realmId}/auth/login`，登录后回到验证页面
- 状态反馈：输入无效/过期码提示「设备码无效或已过期」；授权成功提示「授权成功，请返回 CLI 工具」；授权拒绝提示「授权已拒绝」
- 通过 `verification_uri_complete` 访问时，`user_code` 自动填入输入框
- Client App 设置页提供 Device Code Grant 启用/禁用开关，默认为禁用状态

## API 相关约束

- 协议合规：实现 RFC 8628 规定的全部端点、参数和错误码；两处已记录偏差——`access_denied` 返回 403 Forbidden、令牌轮询不接受 `client_id` 参数（偏差理由见本节下述条目与业务规则「轮询错误码」）
- 不需要 `redirect_uri` 参数（与授权码流程的关键区别）；不需要 `client_secret`（适用于 public client / CLI 场景）
- 令牌轮询不接受也不校验 `client_id`——客户端身份在设备授权时即绑定于 device_code 的服务端状态，轮询仅凭 `device_code` 加 Realm 定位事务；RFC 8628 允许（不强制）client 参数，缺失不破坏协议兼容性
- 限流：verify 与 confirm 各自按用户限制为每 300 秒 20 次；授权请求入口按来源 IP 限制为每 60 秒 10 次；不维护「单 Client App 同时处于 pending 的设备码数量」额外状态
- 设备验证 API 要求用户已登录（session 认证）

## 参考资料

- 用户故事：US-DC-001～005（`docs/user-stories/auth/device-code.md`）
- 协议标准：RFC 8628 — OAuth 2.0 Device Authorization Grant（https://datatracker.ietf.org/doc/html/rfc8628）
- 相关 PRD：`docs/prd/auth/oauth.md`（OAuth 会话与授权码体系）、`docs/prd/integration/client-app.md`（Client App 启停配置）、`docs/prd/core/legal-consent-account-deletion.md`（登录同意闸门）
