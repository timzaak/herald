# Herald

[中文](README-zh.md) | English

[![CI Pipeline](https://github.com/timzaak/herald/actions/workflows/ci.yml/badge.svg)](https://github.com/timzaak/herald/actions/workflows/ci.yml)
[![CD Pipeline](https://github.com/timzaak/herald/actions/workflows/cd.yml/badge.svg)](https://github.com/timzaak/herald/actions/workflows/cd.yml)
[![Release](https://img.shields.io/github/v/release/timzaak/herald)](https://github.com/timzaak/herald/releases/latest)
[![Ask DeepWiki](https://img.shields.io/badge/Ask-DeepWiki-8A2BE2)](https://deepwiki.com/timzaak/herald)
[![Dependency Audit](https://github.com/timzaak/herald/actions/workflows/dependency-audit.yml/badge.svg)](https://github.com/timzaak/herald/actions/workflows/dependency-audit.yml)
[![License](https://img.shields.io/github/license/timzaak/herald)](LICENSE)

**A safer, AI-ready account system for products built with AI coding tools — with billing, credits, and an admin console wired in.**

Run it yourself: isolated realms, RBAC, passkeys, and TOTP 2FA out of the box, every user record in your own Postgres, and the security-relevant code open for you to read. Hand the repo to your AI coding tool, and it starts from a working, wired-together product instead of improvising accounts from a blank project. Licensed under Apache-2.0, with no per-user license fee.

[Website](https://www.fornetcode.com) · [Live demo](https://auth.fornetcode.com) · [Get started](https://www.fornetcode.com/en/docs/getting-started) · [Star on GitHub](https://github.com/timzaak/herald)

## Why Herald

AI tools build the product itself in days. The parts users never see then take weeks: accounts, tenant isolation, roles, subscriptions, usage credits, an admin console. And the account layer is security-critical — auth written from scratch, by you or by an AI tool, tends to look finished and quietly miss what attackers look for. This is the last code you want improvised.

Herald is a safer account system for that situation. It ships multi-tenant identity the standard way — isolated realms, RBAC, passkeys, TOTP 2FA, audit trails — self-hosted, so every user record sits in your own Postgres instead of a third party's cloud, and the security-relevant paths are Rust you can read rather than a black box.

Identity, payments, entitlements, and usage all live in Herald, so the connections between them are code you can read and change:

- a purchase grants access and credits;
- a refund or canceled subscription revokes them;
- every tenant can have its own users, roles, apps, branding, and billing setup.

If all you need is login plus card payments, a hosted service is less work. Herald pays off when you want tenant-level control, credit-based pricing, or user data in your own database — and an account layer you didn't improvise.

## What you get

| Area | Included capabilities |
|------|-----------------------|
| **Multi-tenant identity** | Isolated realms, email/password and one-time-code login, phone-number login with SMS codes, Google, GitHub, Apple, Facebook, WeChat, Discord, and LDAP login, passkeys, TOTP 2FA, an OpenID Connect layer, Cloudflare Turnstile bot protection |
| **Authorization and apps** | Realm-level RBAC, organizations with their own roles and membership, Client Apps, API keys, OAuth 2.0, device authorization, cross-app SSO |
| **Billing and payments** | Stripe, Creem, and WeChat Pay, App Store / Google Play in-app purchases, subscriptions, one-time purchases, multi-currency pricing, invoices, payment-to-entitlement mapping, payment and credit-consumption statistics |
| **Credits and usage** | Prepaid balances, top-ups, refunds, expiry, per-user ledgers, grants, rolling quota windows |
| **Admin and operations** | Users, roles, billing, credits, apps, tenant settings, audit trails, account lifecycle management |
| **Product customization** | Custom domains, white-label branding, transactional email, versioned legal agreements, API docs, SDKs |
| **Lightweight deployment** | Single Alpine-based Docker image (~50 MiB compressed) bundling the Rust backend, React admin console, and default config |

It targets products built with AI coding tools that need a real account system — and, for many of them, a paywall, free allowances, paid plans, metered usage, or credit-based pricing.

## How integration works

`herald-auth-web` handles register, login, second factors, and silent token refresh in the browser:

```ts
import { createHeraldClient } from 'herald-auth-web'

const client = createHeraldClient({
  baseUrl: 'https://auth.example.com',
  realmId: '<your-realm>',
  clientId: '<your-client-app>',
})

const result = await client.login({ email: 'user@example.com', password: '••••••••' })
// result.kind: 'success' | 'requires-second-factor' | 'consent-required' | 'oauth-redirect'
```

On the server, `herald-sdk` (Node and Rust) checks permissions and credit balances against the same records:

```ts
import { HeraldClient } from 'herald-sdk'

const herald = new HeraldClient('https://your-herald-instance.com', '<your-api-key>')

const check = await herald.checkPermission({
  accessToken: 'user-browser-token',
  rules: [{ resource: 'document', action: 'read' }],
})

const balance = await herald.getBalance('realm-id', 'user-id')
```

Before the browser SDK can call the API from your page, add the page origin to the Client App's `allowed_origins` in the Herald console.

## Try it

Nothing to install: open [auth.fornetcode.com](https://auth.fornetcode.com) and click **Create Your Realm**. You become the admin of an isolated tenant with its own users and billing setup, so you can experiment without touching anyone else's data.

To run locally you need Python 3.12+ with [uv](https://github.com/astral-sh/uv), Docker, Cargo, and npm:

```bash
git clone https://github.com/timzaak/herald.git
cd herald
uv run scripts/demo-start.py
```

The frontend comes up on http://localhost:3000 and the backend API on http://localhost:8080. For manual setup and next steps, see the [getting started guide](https://www.fornetcode.com/en/docs/getting-started).

Stuck on setup, or evaluating Herald for your product? Email [zsy.evan@gmail.com](mailto:zsy.evan@gmail.com).

## Built for AI-assisted iteration

The repo is meant to be modified by AI coding tools:

- Docs for LLMs: [llms.txt](https://www.fornetcode.com/llms.txt) (index) · [llms-full.txt](https://www.fornetcode.com/llms-full.txt) (full text) · append `.md` to any docs URL for Markdown
- API reference (OpenAPI): [`docs-web/openapi.json`](docs-web/openapi.json)
- MCP server with OAuth browser sign-in, no API key, no secret:

  ```bash
  claude mcp add --transport http herald https://your-herald-host/mcp/your-realm-id
  ```

Setup and tool reference: [MCP integration for AI agents](https://www.fornetcode.com/en/docs/integration/mcp).

[herald-app-example](https://github.com/timzaak/herald-app-example) is a complete Flutter app that integrates Herald authentication and was developed entirely with AI; you can use it as a reference. Herald itself is developed with a hybrid Claude Code, GLM, and Codex workflow, built on [T-Tools](https://github.com/timzaak/web-dev-skills).

## Talk to us

Building a product on Herald? We'd love to hear what you're making.

- 🐛 [Open an issue](https://github.com/timzaak/herald/issues) for bugs and feature requests
- ✉️ [zsy.evan@gmail.com](mailto:zsy.evan@gmail.com) for deployment help, feedback, or just to tell us what you're building

## License

Herald is licensed under [Apache-2.0](LICENSE). You can use, modify, and distribute it, including in commercial products; there is no per-user license fee.
