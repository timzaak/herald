export interface HomeTexts {
  badge: string;
  heroTitle: string;
  heroDesc: string;
  getStarted: string;
  liveDemo: string;
  accent: string;
  skillPrompt: string;
  local: string;
  requirements: string;
  copy: string;
  copied: string;
  failed: string;
  featureSectionTitle: string;
  features: {
    title: string;
    desc: string;
    bullets: string[];
  }[];
  compareSectionTitle: string;
  compareHeaders: {
    herald: string;
    auth0: string;
    supabase: string;
    keycloak: string;
  };
  compareRows: {
    label: string;
    herald: string;
    auth0: string;
    supabase: string;
    keycloak: string;
  }[];
  faqSectionTitle: string;
  faq: {
    question: string;
    answer: string;
  }[];
  ctaTitle: string;
  ctaContactHint: string;
  starGithub: string;
  footer: {
    copyright: string;
    contact: string;
    privacy: string;
    terms: string;
  };
}

export const en: HomeTexts = {
  badge: "Open source · Self-hosted",
  heroTitle: "One account for",
  accent: "login and billing.",
  heroDesc:
    "Self-hosted authentication, subscriptions and usage credits for every tenant.",
  skillPrompt: "Add Herald auth to my app: fornetcode.com/SKILL.md",
  liveDemo: "Try live demo",
  local: "Run locally",
  requirements:
    "Requires Git, Docker, uv, Rust and Node.js with npm. Restarting stops the previous demo and clears its logs.",
  copy: "Copy",
  copied: "Copied",
  failed: "Select and copy manually",
  getStarted: "Setup guide",
  featureSectionTitle: "One account, six capabilities",
  features: [
    {
      title: "Tenant isolation",
      desc: "Give each tenant its own users and branding.",
      bullets: [
        "Email/password and one-time-code login",
        "Google, GitHub, Apple, WeChat, Discord, LDAP",
        "Passkeys, TOTP 2FA, OpenID Connect",
      ],
    },
    {
      title: "Roles & teams",
      desc: "Set access by role, team and app.",
      bullets: [
        "Per-realm roles and org tiers",
        "Client App registration",
        "OAuth 2.0, device flow, cross-app SSO",
      ],
    },
    {
      title: "Payments",
      desc: "Turn purchases into access.",
      bullets: [
        "Stripe, Creem (merchant of record), WeChat Pay",
        "App Store / Google Play in-app purchases",
        "Multi-currency pricing & invoices",
      ],
    },
    {
      title: "Usage credits",
      desc: "Meter usage against prepaid balances.",
      bullets: [
        "Top-ups, refunds, expiry",
        "Per-user ledgers & grants",
        "Rolling quota windows",
      ],
    },
    {
      title: "Consent",
      desc: "Track agreement versions by tenant.",
      bullets: [
        "Version-bound re-consent",
        "Hosted or external pages",
        "Auditable account deletion",
      ],
    },
    {
      title: "AI agents",
      desc: "Query your tenant through MCP.",
      bullets: [
        "Nine read-only tools",
        "Browser OAuth + per-user RBAC",
        "Streamable HTTP at /mcp/{realmId}",
      ],
    },
  ],
  compareSectionTitle: "Herald vs. the alternatives",
  compareHeaders: {
    herald: "Herald",
    auth0: "Auth0",
    supabase: "Supabase",
    keycloak: "Keycloak",
  },
  compareRows: [
    {
      label: "Multi-tenant auth",
      herald: "Included",
      auth0: "Enterprise only",
      supabase: "Manual setup",
      keycloak: "Included",
    },
    {
      label: "Subscription billing",
      herald: "Built-in",
      auth0: "No",
      supabase: "No",
      keycloak: "No",
    },
    {
      label: "Points & credits",
      herald: "Built-in",
      auth0: "No",
      supabase: "No",
      keycloak: "No",
    },
    {
      label: "Self-hosted",
      herald: "Yes",
      auth0: "Cloud service",
      supabase: "Yes",
      keycloak: "Yes",
    },
    {
      label: "Open source",
      herald: "Apache-2.0",
      auth0: "No",
      supabase: "Partial",
      keycloak: "Apache-2.0",
    },
  ],
  faqSectionTitle: "Frequently asked questions",
  faq: [
    {
      question: "What is Herald?",
      answer:
        "An open-source, self-hosted account system for products built with AI coding tools. One Apache-2.0 codebase ships multi-tenant auth — isolated realms, RBAC, passkeys, TOTP 2FA, audit trails — plus billing, payments, credits, and an admin console, and you keep adapting it with AI coding tools.",
    },
    {
      question: "How does Herald help me build faster?",
      answer:
        "The product itself takes days with AI tools; the parts users never see take weeks. Instead of stitching an auth provider, a payment provider, and a billing service, you start with those systems connected. When each provider has its own user IDs and webhooks, one dropped webhook can lock out a paying customer; in Herald those connections are one codebase.",
    },
    {
      question: "Why not let my AI coding tool write the auth from scratch?",
      answer:
        "It can, but auth is security-critical: generated code can look finished while missing token expiry, tenant isolation, rate limiting, or safe credential handling. Herald gives the agent a working, standard account system to integrate against — browser and server SDKs, OpenAPI, llms.txt docs, and an MCP server — so the AI wires up real interfaces instead of inventing security logic.",
    },
    {
      question: "How is Herald different from an auth provider?",
      answer:
        "An auth provider stops at identity. Herald also handles subscriptions, one-time payments, entitlements, credits, invoices, and tenant administration, so paid access and product usage share one foundation.",
    },
    {
      question: "When is a hosted service the better choice?",
      answer:
        "If you only need login plus card payments and don't mind per-user pricing, a hosted auth service is less work. Herald pays off when you want tenant-level control, credit-based pricing, or user data in your own database.",
    },
    {
      question: "What does multi-tenant mean in Herald?",
      answer:
        "Herald organizes your users and data into isolated realms. Each realm is a separate tenant with its own users, OAuth providers, client apps, and billing plans. Data between realms is fully isolated.",
    },
    {
      question: "How do I deploy Herald?",
      answer:
        "Docker Compose runs three containers: the Herald app, PostgreSQL, and Redis. You need a Linux server (Ubuntu 22.04+, 2GB RAM), Docker Engine 24+, and a domain. Add Caddy as a reverse proxy when you want HTTPS; it fetches and renews certificates automatically.",
    },
    {
      question: "What payment providers does Herald support?",
      answer:
        "Stripe, Creem, and WeChat Pay, plus App Store and Google Play in-app purchases. Creem acts as merchant of record and handles tax compliance. You create plans, map them to providers, and assign them to client apps.",
    },
    {
      question: "What tech stack does Herald use?",
      answer:
        "Herald uses Rust (Axum framework) for the backend API and React with TypeScript for the frontend. Data is stored in PostgreSQL with SeaORM, and Redis handles sessions and caching.",
    },
    {
      question: "Is Herald free and open source?",
      answer:
        "Yes. Herald is released under the Apache-2.0 license. You can use, modify, and distribute it freely, including for commercial projects, with no per-user license fee.",
    },
    {
      question: "Can I get help evaluating or deploying Herald?",
      answer:
        "Yes. Email zsy.evan@gmail.com and tell us about your product; we can help with deployment, payment-provider setup, and architecture questions. Bugs and feature requests can go to the GitHub issue tracker.",
    },
  ],
  ctaTitle: "Ready to try Herald?",
  ctaContactHint: "Questions, or building something with Herald? Email us:",
  starGithub: "Star on GitHub",
  footer: {
    copyright: "Herald · Apache 2.0",
    contact: "Contact",
    privacy: "Privacy",
    terms: "Terms",
  },
};

export const zh: HomeTexts = {
  badge: "开源 · 自托管",
  heroTitle: "从登录到计费，",
  accent: "共用一套账户",
  heroDesc: "多租户认证、订阅与积分，部署在自己的服务器上。",
  skillPrompt: "为我的应用接入 Herald 认证: fornetcode.com/SKILL.md",
  liveDemo: "在线体验",
  local: "本地启动",
  requirements:
    "需要 Git、Docker、uv、Rust 和 Node.js（含 npm）\n重新启动会停止旧 Demo 并清理其日志",
  copy: "复制命令",
  copied: "已复制",
  failed: "请手动选择并复制",
  getStarted: "查看安装指南",
  featureSectionTitle: "一个账户，六种能力",
  features: [
    {
      title: "租户隔离",
      desc: "每个租户独立管理用户与品牌。",
      bullets: [
        "邮箱密码与邮箱验证码登录",
        "Google、GitHub、Apple、微信、Discord、LDAP",
        "Passkey、TOTP 双因素、OpenID Connect",
      ],
    },
    {
      title: "角色与组织",
      desc: "按角色、组织和应用分配权限。",
      bullets: [
        "Realm 级角色与组织层级",
        "客户端应用注册",
        "OAuth 2.0、设备授权、跨应用单点登录",
      ],
    },
    {
      title: "订阅支付",
      desc: "用户完成支付，即可获得对应权益。",
      bullets: [
        "Stripe、Creem（Merchant of Record）、微信支付",
        "App Store / Google Play 内购",
        "多币种定价与发票",
      ],
    },
    {
      title: "用量积分",
      desc: "按实际用量扣减预付积分。",
      bullets: ["充值、退款、过期", "用户账本与积分发放", "多时间窗滚动配额"],
    },
    {
      title: "协议与合规",
      desc: "记录用户同意的协议版本。",
      bullets: ["版本绑定的重新同意", "托管或外部页面", "可审计的账户注销"],
    },
    {
      title: "AI 助手",
      desc: "通过 MCP 按权限查询租户数据。",
      bullets: [
        "九个只读工具",
        "浏览器 OAuth + 用户级 RBAC",
        "/mcp/{realmId} Streamable HTTP",
      ],
    },
  ],
  compareSectionTitle: "Herald 与常见方案对比",
  compareHeaders: {
    herald: "Herald",
    auth0: "Auth0",
    supabase: "Supabase",
    keycloak: "Keycloak",
  },
  compareRows: [
    {
      label: "多租户认证",
      herald: "内置",
      auth0: "企业版",
      supabase: "需手动配置",
      keycloak: "内置",
    },
    {
      label: "订阅计费",
      herald: "内置",
      auth0: "否",
      supabase: "否",
      keycloak: "否",
    },
    {
      label: "积分与信用点",
      herald: "内置",
      auth0: "否",
      supabase: "否",
      keycloak: "否",
    },
    {
      label: "自托管",
      herald: "支持",
      auth0: "云服务",
      supabase: "支持",
      keycloak: "支持",
    },
    {
      label: "开源",
      herald: "Apache-2.0",
      auth0: "否",
      supabase: "部分",
      keycloak: "Apache-2.0",
    },
  ],
  faqSectionTitle: "常见问题",
  faq: [
    {
      question: "Herald 是什么？",
      answer:
        "一个开源、自托管的账户体系，面向用 AI 编程工具构建的产品。一套 Apache-2.0 代码提供多租户认证——Realm 隔离、RBAC、Passkey、TOTP 双因素、审计轨迹——外加计费、支付、积分和管理后台，可以持续用 AI 编程工具改造。",
    },
    {
      question: "Herald 怎么帮我更快构建产品？",
      answer:
        "产品本体用 AI 工具几天就能做出来，用户看不见的部分要耗几周。与其拼接认证、支付、计费三家服务，不如从已连接的系统开始。每家服务有自己的用户 ID 和 webhook，一次 webhook 丢失就可能让付费用户失去访问；在 Herald 里这些连接是同一套代码。",
    },
    {
      question: "为什么不让 AI 编程工具直接从零写认证？",
      answer:
        "可以写，但认证是安全攸关的代码：生成的代码看起来能用，却可能漏掉 token 过期、租户隔离、限流或凭证安全处理这些环节。Herald 给 agent 一套现成的、标准的账户体系去接入——浏览器和服务端 SDK、OpenAPI、llms.txt 文档和 MCP 服务——AI 对接的是真实接口，不是自己发明安全逻辑。",
    },
    {
      question: "Herald 和单纯的认证服务有什么不同？",
      answer:
        "认证服务止步于身份。Herald 还处理订阅、一次性支付、权益、积分、发票和租户管理，让付费访问和产品用量共用同一套底座。",
    },
    {
      question: "什么时候托管服务是更好的选择？",
      answer:
        "如果你只需要登录加刷卡，也不在意按用户数付费，托管认证服务更省事。需要租户级控制、按积分计价，或者要求用户数据放在自己的数据库里时，Herald 才划算。",
    },
    {
      question: "Herald 中的多租户是什么意思？",
      answer:
        "Herald 把用户和数据组织到相互隔离的 Realm 中。每个 Realm 是独立的租户，有自己的用户、OAuth 提供商、客户端应用和计费计划。Realm 之间的数据完全隔离。",
    },
    {
      question: "如何部署 Herald？",
      answer:
        "Docker Compose 跑三个容器：Herald 应用、PostgreSQL 和 Redis。你需要一台 Linux 服务器（Ubuntu 22.04+，2GB 内存）、Docker Engine 24+ 和一个域名。需要 HTTPS 时加 Caddy 做反向代理，证书自动申请和续期。",
    },
    {
      question: "Herald 支持哪些支付提供商？",
      answer:
        "Stripe、Creem 和微信支付，另有 App Store / Google Play 内购。Creem 作为 Merchant of Record 负责税务合规。你创建订阅计划，映射到支付提供商，再分配给客户端应用。",
    },
    {
      question: "Herald 使用什么技术栈？",
      answer:
        "后端用 Rust（Axum 框架）提供 API，前端是 React + TypeScript。数据存在 PostgreSQL（SeaORM），Redis 负责会话与缓存。",
    },
    {
      question: "Herald 免费开源吗？",
      answer:
        "是。Herald 采用 Apache-2.0 许可证发布，可以自由使用、修改和分发，包括商业项目，不收按用户数计算的许可证费用。",
    },
    {
      question: "评估或部署 Herald 时可以获得帮助吗？",
      answer:
        "可以。发邮件到 zsy.evan@gmail.com 说明你的产品场景，我们可以协助部署、支付提供商接入和架构问题。Bug 与功能需求也可以提交 GitHub Issue。",
    },
  ],
  ctaTitle: "开始体验 Herald",
  ctaContactHint: "有疑问，或正在基于 Herald 构建产品？欢迎邮件联系：",
  starGithub: "Star on GitHub",
  footer: {
    copyright: "Herald · Apache 2.0",
    contact: "联系我们",
    privacy: "隐私政策",
    terms: "服务条款",
  },
};
