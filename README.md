# Herald

[中文](README-zh.md) | English

[![CI Pipeline](https://github.com/timzaak/herald/actions/workflows/ci.yml/badge.svg)](https://github.com/timzaak/herald/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/timzaak/herald)](https://github.com/timzaak/herald/releases/latest)
[![License](https://img.shields.io/github/license/timzaak/herald)](LICENSE)

**Herald is a self-hosted, multi-tenant account system. Manage sign-in, permissions, subscriptions, and credits in one console.**

Each tenant has its own users, roles, and billing settings. For example, when a user subscribes to a paid plan, Herald can automatically unlock premium features and grant credits. If you refund the purchase, Herald can revoke that access and reclaim the credits.

User data stays in your database. Herald is licensed under [Apache-2.0](LICENSE) with no per-user license fee.

## Key features

- **Sign-in and security** — Email, SMS codes, social login, passkeys, and two-factor authentication
- **Tenants and permissions** — Tenant isolation, organization membership, role-based access, and cross-app single sign-on
- **Billing and payments** — Subscriptions and one-time purchases via Stripe, Creem, WeChat Pay, and in-app purchases
- **Credits and usage** — Credit grants, top-ups, refunds, expiration, transaction history, and usage quotas
- **Admin console** — Manage users, apps, and tenant settings, and review audit logs and payment statistics
- **Branding** — Custom domains, branding, emails, and user agreements

## Try Herald

Open the [live demo](https://auth.fornetcode.com) and click **Create Your Realm** to explore the console as the admin of your own tenant.

### Run locally

Install Python 3.12+ with [uv](https://github.com/astral-sh/uv), Docker, Cargo, and npm first.

```bash
git clone https://github.com/timzaak/herald.git
cd herald
uv run scripts/demo-start.py
```

Open the [admin console](http://localhost:3000). See the [getting started guide](https://www.fornetcode.com/en/docs/getting-started) for setup and configuration.

## Docs and support

- [Website](https://www.fornetcode.com) · [API reference](https://www.fornetcode.com/docs/openapi) · [Browser SDK](sdk/web/README.md) · [Node.js SDK](sdk/node/README.md) · [Rust SDK](sdk/rust/README.md)
- For AI coding tools, see the [LLM docs](https://www.fornetcode.com/llms.txt) and [MCP integration guide](https://www.fornetcode.com/en/docs/integration/mcp).
- [Open an issue](https://github.com/timzaak/herald/issues) · [Email us](mailto:zsy.evan@gmail.com)
