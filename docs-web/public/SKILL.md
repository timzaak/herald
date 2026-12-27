---

name: herald-setup
description: Integrate Herald self-hosted multi-tenant authentication, RBAC, billing, prepaid credits, webhooks, and MCP into a web or backend application.
---

# Herald Integration Skill

Use this guide when asked to add **Herald** authentication, authorization, subscriptions, or usage credits to an application.

Herald is an open-source (Apache-2.0), self-hosted multi-tenant account system built with Rust + React.

- Docs site: `https://www.fornetcode.com`
- LLM index: `https://www.fornetcode.com/llms.txt`
- Full docs dump: `https://www.fornetcode.com/llms-full.txt`
- Live demo: `https://auth.fornetcode.com`
- GitHub: `https://github.com/timzaak/herald`

---

## 1. Choose the Right SDK

| Use case                                                                    | Package              | Runtime                    |
| --------------------------------------------------------------------------- | -------------------- | -------------------------- |
| Browser login, register, Passkey, TOTP, Email OTP, token refresh            | `herald-auth-web`    | Browser (ESM / CDN IIFE)   |
| Server permission checks, orgs, billing, credits, user attributes, webhooks | `herald-sdk` (npm)   | Node.js 18+                |
| Server permission checks, orgs, billing, credits, user attributes           | `herald-sdk` (crate) | Rust (`tokio` + `reqwest`) |
| AI agent read-only tenant queries                                           | MCP `/mcp/{realmId}` | Streamable HTTP            |

Do **not** invent custom JWT parsing, password hashing, refresh rotation, or session logic from scratch. Always call the Herald SDKs or documented HTTP APIs.

---

## 2. Prerequisites from the User / Instance

Before writing integration code, confirm or read from env vars:

- `HERALD_BASE_URL` - Origin of the Herald instance (e.g. `https://auth.example.com`).
- `HERALD_REALM_ID` - Target tenant realm ID.
- `HERALD_CLIENT_ID` - Registered Client App `clientId` (for browser SDK).
- `HERALD_CLIENT_APP_UUID` - Client App UUID `id` (only needed for `consumePoints`, different from `clientId`).
- `HERALD_API_KEY` - Realm/service API key for `X-API-Key` (**server-side only**, never expose in browser code).
- `HERALD_WEBHOOK_SECRET` - Optional HMAC-SHA256 secret(s) for outbound webhook verification.

Remind the user to add the exact frontend origin (scheme + host + port, e.g. `http://localhost:5173` or `https://app.example.com`) to the Client App's **`allowed_origins`** in the Herald console. Unregistered origins fail CORS and surface as `HeraldError { kind: 'network' }`.

---

## 3. Browser Authentication (`herald-auth-web`)

```bash
npm install herald-auth-web
```

```ts
import { createHeraldClient, HeraldError } from "herald-auth-web";

export const herald = createHeraldClient({
  baseUrl: import.meta.env.VITE_HERALD_BASE_URL,
  realmId: import.meta.env.VITE_HERALD_REALM_ID,
  clientId: import.meta.env.VITE_HERALD_CLIENT_ID,
  onSessionChange: (event) => {
    if (event.type === "session-expired") {
      // Redirect user to your login screen
    }
  },
});
```

### Login (handle every discriminated branch)

```ts
const result = await herald.login({ email, password });

switch (result.kind) {
  case "success":
    // Authenticated; access token stays in memory and refreshes silently
    break;
  case "requires-second-factor":
    // result.secondFactors contains 'totp' and/or 'passkey'
    // For TOTP: await herald.verifyTotp({ tempToken: result.tempToken, code })
    // For Passkey: pass { tempToken: result.tempToken } to herald.passkey.loginBegin(...)
    break;
  case "consent-required":
    // Render result.agreements, then re-call login({ ..., agreements: result.agreements })
    break;
  case "oauth-redirect":
    window.location.href = result.redirectTo;
    break;
}
```

### Passwordless Email OTP

```ts
const sent = await herald.loginWithEmailOtp.send({ email });
if (sent.kind === "conflict" && sent.code === "consent_required") {
  // Show sent.agreements to user, then re-send with accepted { agreementType, versionId } pairs
}
const result = await herald.loginWithEmailOtp.verify({ email, code });
```

### Passkey (WebAuthn)

```ts
import { performPasskeyAssertion } from "herald-auth-web";

const begin = await herald.passkey.loginBegin({}); // pass { tempToken } for 2FA
const assertion = await performPasskeyAssertion(begin.options);
const result = await herald.passkey.loginFinish({
  authToken: begin.authToken,
  assertion,
});
```

### Error Handling & SSR

- Branch on `e instanceof HeraldError` and `e.kind` (`'unauthorized'`, `'rate-limited'`, `'validation'`, `'network'`, `'ssr-no-storage'`, etc.).
- In SSR/Node environments, `createHeraldClient` throws `ssr-no-storage` unless a custom `storage` adapter (e.g. `memoryStorage()`) is injected.
- Access tokens live in memory only; refresh tokens default to `localStorage` with server-side rotation and reuse detection. Pass `storage: memoryStorage()` if you want zero persistence across reloads.

---

## 4. Backend Verification, Billing & Credits (`herald-sdk`)

### Node.js / TypeScript

```bash
npm install herald-sdk
```

```ts
import { HeraldClient, verifyAndParseWebhookEvent } from "herald-sdk";

const herald = new HeraldClient(
  process.env.HERALD_BASE_URL!,
  process.env.HERALD_API_KEY!,
  300, // permission cache TTL in seconds
);

// 1. Permission check (cached for TTL)
const perm = await herald.checkPermission({
  accessToken,
  rules: [{ resource: "document", action: "read" }],
});
if (!perm.allowed) {
  // perm.error distinguishes token_not_found / invalid_token from a denied rule
}

// 2. Subscriptions (requires realm admin key with billing.view)
const subs = await herald.listUserSubscriptions(realmId, userId);
const detail = await herald.getSubscription(realmId, subscriptionId);

// 3. Credits / Points (use client app UUID `id`, NOT `clientId`)
const balance = await herald.getBalance(realmId, userId);
const consumed = await herald.consumePoints(
  realmId,
  userId,
  process.env.HERALD_CLIENT_APP_UUID!,
  100,
  "API usage",
  idempotencyKey,
);

// 4. Organizations
const orgCheck = await herald.checkOrgPermission(realmId, orgId, {
  userId,
  rules: [{ resource: "project", action: "delete" }],
});

// 5. User attributes (merge-write semantics; null or [] clears)
const attrs = await herald.getUserAttributes(realmId, userId);
await herald.setUserAttributes(realmId, userId, {
  attributes: { plan: "pro", tags: ["vip"] },
});
```

### Webhook Verification (use raw request body)

```ts
app.post(
  "/webhooks/herald",
  express.raw({ type: "application/json" }),
  (req, res) => {
    const event = verifyAndParseWebhookEvent({
      payload: req.body, // Buffer/raw bytes - NOT parsed JSON
      headers: req.headers,
      secret: process.env.HERALD_WEBHOOK_SECRET!, // or string[] during key rotation
    });
    // Handle event.type (e.g. 'role.granted', 'user.disabled')
    res.sendStatus(200);
  },
);
```

### Rust

Add `herald-sdk` from crates.io or the repo (`sdk/rust`):

```rust
use herald_sdk::{Client, PermissionCheckRequest, Rule};
use std::time::Duration;

let client = Client::new(
    std::env::var("HERALD_BASE_URL")?,
    std::env::var("HERALD_API_KEY")?,
    Some(Duration::from_secs(300)),
);

let resp = client.check_permission(PermissionCheckRequest {
    access_token,
    rules: vec![Rule {
        resource: "document".to_string(),
        action: "read".to_string(),
    }],
}).await?;
```

---

## 5. Run Herald Locally (Optional)

```bash
git clone https://github.com/timzaak/herald.git
cd herald
npm ci --prefix frontend
uv run scripts/demo-start.py
```

Requires Git, Docker, `uv`, Rust, and Node.js with npm.

---

## 6. Key Integration Checklist

- [ ] Never expose `HERALD_API_KEY` or webhook secrets in frontend bundles.
- [ ] Register every frontend origin in Client App `allowed_origins` (exact match).
- [ ] Handle all `result.kind` branches returned by `login()` (including `requires-second-factor` and `consent-required`).
- [ ] Pass the Client App UUID `id` (not `clientId`) and an `idempotencyKey` to `consumePoints`.
- [ ] Verify webhooks over **raw** bytes before JSON parsing.
- [ ] Use a realm admin key with `billing.view` when reading subscriptions.
- [ ] Check `https://www.fornetcode.com/llms.txt` for any additional endpoint or configuration details.
