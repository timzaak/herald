# Herald

中文 | [English](README.md)

[![CI Pipeline](https://github.com/timzaak/herald/actions/workflows/ci.yml/badge.svg)](https://github.com/timzaak/herald/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/timzaak/herald)](https://github.com/timzaak/herald/releases/latest)
[![License](https://img.shields.io/github/license/timzaak/herald)](LICENSE)

**Herald 是一套可自托管的多租户账户系统，在同一个后台管理登录、权限、订阅和积分。**

每个租户都有独立的用户、角色和计费设置。例如，用户订阅付费套餐后，Herald 可以自动开通高级功能并发放积分。用户退款时，Herald 可以收回相应的权限和积分。

用户数据保存在你自己的数据库中。Herald 采用 [Apache-2.0](LICENSE) 许可证，不按用户数收取许可费。

## 主要功能

- **登录与安全**：邮箱、短信验证码、第三方登录、通行密钥和双因素认证
- **租户与权限**：租户隔离、组织成员管理、角色权限和跨应用单点登录
- **计费与支付**：订阅和一次性购买，支持 Stripe、Creem、微信支付和应用内购买
- **积分与用量**：积分发放、充值、退款、过期、收支明细和用量配额
- **管理后台**：管理用户、应用和租户设置，查看审计日志和支付统计
- **品牌定制**：自定义域名、品牌标识、邮件和用户协议

## 快速体验

打开[在线演示](https://auth.fornetcode.com)，点击「开通自己的 Realm」，就能以管理员身份试用独立的租户空间。

### 本地运行

请先安装 Python 3.12+、[uv](https://github.com/astral-sh/uv)、Docker、Cargo 和 npm。

```bash
git clone https://github.com/timzaak/herald.git
cd herald
uv run scripts/demo-start.py
```

启动后访问[管理后台](http://localhost:3000)。安装和配置步骤见[快速开始](https://www.fornetcode.com/zh/docs/getting-started)。

## 文档与支持

- [官网](https://www.fornetcode.com/zh) · [API 参考](https://www.fornetcode.com/docs/openapi) · [浏览器 SDK](sdk/web/README.md) · [Node.js SDK](sdk/node/README.md) · [Rust SDK](sdk/rust/README.md)
- AI 编程工具可使用 [LLM 文档](https://www.fornetcode.com/llms.txt)和 [MCP 接入指南](https://www.fornetcode.com/zh/docs/integration/mcp)。
- [提交问题](https://github.com/timzaak/herald/issues) · [邮件联系](mailto:zsy.evan@gmail.com)
