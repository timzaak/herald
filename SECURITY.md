# Security Policy

Herald is an authentication and authorization system that holds account credentials, session tokens, and billing data. Reports about its security are treated as the highest-priority work in this repository.

## Reporting a Vulnerability

Please report vulnerabilities through **GitHub private vulnerability reporting** (preferred):

- https://github.com/timzaak/herald/security/advisories/new

If GitHub reporting is unavailable, email **zsy.evan@gmail.com** with `[Herald Security]` in the subject.

Please include: affected version (or commit), deployment context (Docker compose / custom), a description of the issue, and steps or a proof-of-concept to reproduce. Do not open a public issue for a suspected vulnerability.

## Response Timeline

These are the maximum targets; in practice most reports get a first reply within a day or two.

| Stage | Target |
|---|---|
| Acknowledge receipt | ≤ 3 business days |
| Assess, reproduce, assign severity | ≤ 7 business days |
| Fix a Critical or High issue | ≤ 14 days from confirmed assessment |
| Fix a Medium issue | ≤ 30 days |
| Fix a Low issue | ≤ 60 days, or bundled with the next release |

If a fix will miss its window, we will say so in the advisory thread rather than stay silent. We credit reporters in release notes by default — tell us if you prefer to stay anonymous.

## Supported Versions

Only the latest minor release line receives security fixes. Older releases do not receive patches — upgrade before reporting an issue against a stale version.

| Version | Supported |
|---|---|
| 0.8.x | Yes |
| < 0.8 | No |

## Scope

In scope: anything in this repository — the Rust backend (`backend/`), the admin console and frontends, the browser/Node/Rust SDKs, and the packaged Docker image defaults.

Out of scope (we will close these without action):

- Deployment issues caused by the operator: exposed management ports, weak or default `ADMIN_PASSWORD` values, disabled TLS, secrets committed to your own repository, or third-party integrations (Stripe, WeChat Pay, SMS providers) configured incorrectly. The [deployment guide](https://www.fornetcode.com/en/docs/deployment) documents the secure defaults.
- Reports from automated scanners without a demonstrated impact or a working proof of concept.
- Social engineering, phishing, or physical attacks against deployments.
- Denial-of-service via volume (rate limits are documented best-effort mitigations, not hard guarantees).
- Vulnerabilities in third-party dependencies — report those upstream, but tell us too so we can update.

## Safe Harbor

We will not pursue legal action against anyone who researches Herald security in good faith, avoids privacy violations and service degradation, and reports findings through the channels above.

## Security Self-Audit

We maintain a self-audit checklist covering the security-relevant paths — authentication flows, token storage and rotation, tenant isolation, permission checks, payment webhook verification, and secret handling — with evidence links into the code and tests:

- https://www.fornetcode.com/en/docs/security
