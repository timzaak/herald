# herald-auth-web

Official Herald browser JavaScript SDK for **third-party web integration**.

Framework-agnostic (React, Vue, or plain HTML), **zero runtime dependencies**
(native `fetch` + `WebCrypto` + `localStorage`). Wraps Herald's browser Bearer
authentication lifecycle — register, email verification, password reset, login
(with TOTP / passkey second factors and passwordless email-OTP / SMS-OTP),
silent access token refresh, logout, and status.

## Install

```bash
npm install herald-auth-web
```

The package is **ESM-only** and browser-only (no CommonJS build; Node/server
use is the server SDK's job). Modern bundlers and ESM CDNs consume it directly.

### CDN / `<script>` (no build step)

A minified IIFE bundle exposing a `Herald` global is published for third-party
pages that integrate via a script tag:

```html
<script src="https://unpkg.com/herald-auth-web"></script>
<script>
  const client = Herald.createHeraldClient({
    baseUrl: 'https://auth.example.com',
    realmId: '<your-realm>',
    clientId: '<your-client-app>',
  })
</script>
```

The `unpkg`/`jsdelivr` package fields resolve to `dist/index.global.js`, so the
bare URL above works; `https://cdn.jsdelivr.net/npm/herald-auth-web` works too.


## Quick start

```ts
import { createHeraldClient, HeraldError } from 'herald-auth-web'

const client = createHeraldClient({
  baseUrl: 'https://auth.example.com', // Herald API origin
  realmId: '<your-realm>',
  clientId: '<your-client-app>',
  onSessionChange: (event) => {
    if (event.type === 'session-expired') {
      // redirect to your login page
    }
  },
})

// Register (nickname is persisted as the user's profile row; the first-party
// UI treats it as required, the API keeps it optional)
await client.register({
  email: 'user@example.com',
  nickname: 'Ada Lovelace',
  password: '••••••••',
})

// Email verification / password reset: the backend sends an email with a link
// that 302-redirects to your pre-registered Client App page. The SDK only
// triggers the send:
await client.triggerVerifyEmail({ email: 'user@example.com' })

// Login — multi-branch result (discriminate on `kind`)
const result = await client.login({ email: 'user@example.com', password: '••••••••' })
switch (result.kind) {
  case 'success':
    // logged in; result.session
    break
  case 'requires-second-factor': {
    // result.secondFactors ⊆ ['totp', 'passkey']; result.tempToken
    const final = await client.verifyTotp({ tempToken: result.tempToken, code: '123456' })
    break
  }
  case 'consent-required':
    // render result.agreements, then re-call login({ ..., agreements: result.agreements })
    break
  case 'oauth-redirect':
    window.location.href = result.redirectTo
    break
}

// Authenticated requests automatically inject Bearer + silently refresh on 401.
```

## Origin pre-registration (CORS)

Herald's CORS policy matches the request origin against the Client App's
`allowed_origins` **exactly**. Before the SDK can call the API from your page,
add your page origin (scheme + host + port, e.g. `https://app.example.com`) to
the Client App's `allowed_origins` in the Herald console.

A non-registered origin surfaces as a `HeraldError { kind: 'network' }` (the
browser cannot distinguish a CORS rejection from a generic network failure).

## Turnstile

If the realm enforces Cloudflare Turnstile, pass the Turnstile token via the
`turnstileToken` field of each method payload.

## Token storage model

- **Access token** — held **only in memory** (never persisted). A page reload
  clears it; the SDK silently refreshes it on the next request.
- **Refresh token** — stored via a pluggable `TokenStorage` interface; the
  **default is `localStorage`**. The backend rotates it on every refresh and
  revokes the whole family on reuse detection.

Tradeoff: a refresh token in `localStorage` is readable by XSS. This matches the
Herald own-frontend risk posture and is mitigated by server-side rotation +
reuse detection + absolute TTL + short-lived access tokens. For higher security,
inject `memoryStorage()` (no persistence across reloads) or a custom adapter:

```ts
import { createHeraldClient, memoryStorage } from 'herald-auth-web'

const client = createHeraldClient({
  baseUrl: 'https://auth.example.com',
  realmId: '<realm>',
  clientId: '<client-app>',
  storage: memoryStorage(),
})
```

## SSR / Node

`createHeraldClient` throws `HeraldError { kind: 'ssr-no-storage' }` when no
`storage` adapter is injected and `localStorage` is unavailable (e.g. SSR/Node).
Inject an explicit adapter in non-browser environments.

## Passkey login

Passkey login is two steps with a browser WebAuthn assertion in between:

```ts
import { performPasskeyAssertion } from 'herald-auth-web'

// 1FA passkey login
const begin = await client.passkey.loginBegin({})
const assertion = await performPasskeyAssertion(begin.options)
const result = await client.passkey.loginFinish({ authToken: begin.authToken, assertion })

// 2FA passkey login (after a `requires-second-factor` result):
// const begin = await client.passkey.loginBegin({ tempToken })
```

Passkey RP isolation requires your page origin to match the Client App's
pre-registered origin.

## Passwordless email-OTP login

Email-OTP is an independent **passwordless first factor** (not a second factor).
`send` resolves a discriminated result: the two 409 control-flow outcomes —
`consent_required` (auto-register consent gate; render `agreements` and re-send
with them) and `email_not_registered` (auto-register off) — arrive as
`{ kind: 'conflict' }` instead of throwing:

```ts
const sent = await client.loginWithEmailOtp.send({ email: 'user@example.com' })
if (sent.kind === 'conflict' && sent.code === 'consent_required') {
  // render sent.agreements (each entry carries the raw backend summary on
  // `.raw` for display), then re-send with the accepted pairs:
  await client.loginWithEmailOtp.send({
    email: 'user@example.com',
    agreements: sent.agreements.map(({ agreementType, versionId }) => ({ agreementType, versionId })),
  })
}

// Verify applies the issued token set on success (same as login).
const result = await client.loginWithEmailOtp.verify({ email: 'user@example.com', code: '123456' })
```

## Passwordless SMS-OTP login

SMS-OTP is an independent **passwordless first factor** (not a second factor).
`send` always resolves `{ kind: 'sent', message, expiresInSeconds, maskedPhone }`
— registered and unregistered/inactive numbers return the identical uniform 200
(anti-enumeration, DEC-support-phone-001); there is no 409 conflict branch. A
client app with phone login disabled throws
`HeraldError { kind: 'forbidden', code: 'phone_login_disabled_for_client' }`
instead of faking success:

```ts
const sent = await client.loginWithSmsOtp.send({ phone: '+8613800138000' })

// Verify normalizes through the same multi-branch `LoginResult` as `login`
// (`requires-second-factor` / `consent-required` / `oauth-redirect` supported).
const result = await client.loginWithSmsOtp.verify({ phone: '+8613800138000', code: '123456' })
```

`verify` rejects unknown numbers, expired/wrong/exhausted codes and invalidated
contexts with the backend's uniform
`HeraldError { kind: 'validation', status: 400 }` — the failure never reveals
whether the number is registered. `send` also accepts an optional per-call
`locale` (see [Email request language](#email-request-language)) which the
backend uses to pick the SMS template language.

A legal-consent gate answers `consent-required` **after** consuming the
one-time code, so re-submitting `verify` with `agreements` cannot pass it.
Record the consent through the gate's `restrictedSession` instead (scoped
`consent-record` family, same contract as the One-Tap gate), then start a fresh
send + verify to mint the full session:

```ts
if (result.kind === 'consent-required' && result.restrictedSession) {
  // Authenticate the consent-record request with the scoped family
  // (host apps inject it via client.tokens.setTokens / their transport).
  await recordUserConsent(result.agreements, result.restrictedSession)
  const fresh = await client.loginWithSmsOtp.send({ phone })
  // ... verify again — the satisfied gate lets the full session through.
}
```

## Email request language

Auth emails (login codes, verification and reset links, email change,
signup) render in the request's language. Set it at the client level with
a static value or a getter, or per call on the email-triggering
methods (`register`, `triggerVerifyEmail`, `requestPasswordReset`,
`loginWithEmailOtp.send`) and the SMS login code send
(`loginWithSmsOtp.send`, used for SMS template selection) — the per-call
value wins:

```ts
const client = createHeraldClient({
  // re-read per request; anonymous requests carry it too
  locale: () => document.documentElement.lang || undefined,
})

// per call, overriding the client-level setting:
await client.register({ email, password, locale: 'zh-CN' })
```

Omitting `locale` everywhere keeps requests byte-identical to previous
SDK versions: no header is sent and the backend falls back to English.
An explicitly set `Accept-Language` header is never overridden.

## Preferred locale (email language)

A signed-in user's UI-language switch can be mirrored into the server-side
preferred locale — the value backend-rendered auth emails follow once
stored (otherwise frozen at the registration-time seed):

```ts
await client.setPreferredLocale('zh-CN')
```

The SDK never auto-syncs: the host app decides when a switch is a
preference statement (typically its language switcher, or right after
login).

## Error handling

Every method rejects with a `HeraldError`. Branch on the stable `kind`:

```ts
try {
  await client.login({ email, password })
} catch (e) {
  if (e instanceof HeraldError) {
    switch (e.kind) {
      case 'unauthorized': // bad credentials
      case 'rate-limited': // 429
      case 'validation':   // 400
      case 'network':      // fetch failed / CORS
      // ...
    }
  }
}
```

## Out of scope

This SDK wraps only the `/login` direct-signed `CustomUserUi` credential class
(no PKCE → FirstParty), and the authentication lifecycle. Server-side resource
management, high-risk operations (password change, authenticator management,
account deletion), and framework-specific adapters are separate concerns.

## First-party consumption (Herald's own frontend)

Herald's own frontend also consumes this SDK as its token engine
(DEC-js-sdk-013). On top of the third-party surface above it uses the additive
first-party bridge:

- `client.tokens.getAccessToken()` / `setTokens({ accessToken, refreshToken,
  clientId? })` / `clear()` / `bindClientId(clientId)` — inspect / inject the
  token family owned by the host app (e.g. after its own PKCE exchange or
  switch-client, which stay in the host per the scope decision above);
- `client.refresh()` — the public single-flight refresh (shares its in-flight
  promise with the 401 interceptor);
- `login` / `passkey.loginBegin` / `loginWithLdap` / `loginWithSmsOtp.verify`
  accept an optional OAuth context (`oauthClientId`/`redirectUri`/`state`, or
  the `oauth` object where available) which is passed through untouched; the
  backend answers with `redirectTo` and the caller completes the exchange
  itself. The backend enforces the three fields all-or-nothing;
- `consent-required` results carry the raw agreement summary on each entry's
  `raw` field for host apps that render the consent list.

## Regenerating the client

The typed HTTP client is generated from the Herald backend OpenAPI spec:

```bash
npm run generate-api   # cargo export-openapi + @hey-api/openapi-ts
npm run build
```
