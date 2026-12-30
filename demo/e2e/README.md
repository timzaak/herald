# Demo E2E 测试目录

Playwright demo 测试按「操作角色 / 外部依赖」分目录组织，新 demo 一律放入对应目录：

- `realm-admin/` — Realm Admin 角色
- `super-admin/` — Super Admin 角色
- `regular-user/` — 普通用户
- `billing-admin/` — 计费管理员
- `live/` — 依赖真实外部服务或手工步骤的 demo（规则见 [live/README.md](live/README.md)）

根层 8 个 `.e2e.ts` 为遗留文件（早于上述目录约定），除非修复否则不要新增到根层。`fixtures/`、`helpers/`、`pages/`、`selectors.ts`、`secrets/` 为共享基础设施，有意保留在根层。

`helpers/` 根层只放跨领域通用的入口（登录态、环境校验、通用 API 调用等），其余按领域分簇；新 helper 放进对应簇，文件名后缀用 `-helper(s).ts`，不用 `.helpers.ts`：

- `billing/` — 积分与钱包、商品目录与购买、支付模拟、入站支付回调模拟
- `login-methods/` — 各登录方式的 realm 开关、验证码读取与状态重置（Email OTP、短信、LDAP、TOTP、密码重置）
- `diagnostics/` — 失败诊断工具链
- `legal-consent/` — 法律同意
- `external-mcp-server-helpers.ts` / `external-mcp-client-helpers.ts` — mcp-server-auth：参考外部 MCP server fixture 生命周期与受控 MCP 客户端（发现/授权/验签/工具调用/白名单播种）；登记豁免：虽属单一领域但被 realm-admin/regular-user/live 多个旅程目录共用，按「跨领域共用入口」对待，落根层不另建簇

`<role>/helpers/`（如 `billing-admin/helpers/`）只服务该角色目录；跨角色共享的放 `helpers/<领域>/`。

## 内部直写端点（demo/test-only）

- `POST /api/internal/points/{realmId}/quota-entitlement/{grant,revoke}` 绕过用户认证与 `points_distribution_rules`，直接构造/撤销 `PointsQuotaEntitlement`（复刻 webhook 路径产物），供快速 demo/E2E 使用。
- 该端点仅由 `X-Internal-API-Key`（环境变量 `INTERNAL_API_KEY`）防护、fail-closed，不进入 OpenAPI/SDK；生产部署不得配置该密钥，否则构成绕过分发规则的发放入口（安全边界声明见 `docs/prd/billing/points.md` §6）。

运行命令见仓库根 [scripts/index.md](/scripts/index.md)（`uv run scripts/demo-test-runner.py ...`）。

## 组织身份连接

`realm-admin/enterprise-identity.e2e.ts` 需要 PATH 中的 `openssl` 和 `xmlsec1`。仅 Demo 配置启用组织身份连接。测试使用本机临时 HTTPS IdP、回环邮件接收器和 Demo OpenLDAP。请串行运行，测试会短暂启用 Demo admin 的 TOTP 并为临时员工绑定验证器，邮件场景会切换回环投递地址。各场景结束时恢复原配置。

```bash
uv run scripts/demo-test-runner.py demo/e2e/realm-admin/enterprise-identity.e2e.ts --run-id "enterprise-$(date +%s)" --no-ngrok
```
