#!/usr/bin/env python
"""Online demo reset helper: list expired non-admin realms on a Herald deployment.

Authenticates as the admin-realm admin against a running Herald instance,
lists realms through the paginated admin API, and reports the reset
candidates: non-admin realms older than --max-age-hours (demo signups left
behind by visitors).

Authentication follows the admin console's own first-party flow — the admin
API rejects browser tokens from a plain password login (those are
CustomUserUi class; /api/realms requires FirstParty) — a three-step
Authorization Code + PKCE dance, all plain HTTP, no cookies:

  1. GET  /api/oauth/{adminRealm}/authorize   — seeds OAuth state (cache, SET NX)
  2. POST /api/auth/{adminRealm}/login        — with oauthClientId/redirectUri/state;
                                                response `redirect_to` carries the code
  3. POST /api/oauth/{adminRealm}/token       — authorization_code + code_verifier
                                                → FirstParty access_token

`--frontend-url` must be the deployment's configured `[frontend] url`
(redirect_uri is `{frontend-url}/callback`, validated against it).

Deletion gap (verified against v0.8.3): no surface exposes realm deletion —
the repository refuses it by design ("Realm deletion is not supported",
backend/infra/src/realm/mod.rs:210) and the refusal is pinned by a test
(backend/api/src/application/http/realm/tests.rs::test_delete_realm_not_supported).
Without --execute this script is read-only (safe for cron). With --execute it
calls DELETE /api/realms/{id} for each candidate, reports the server's
refusal, and exits 2 — so the same command starts deleting unchanged if a
future release adds the endpoint.

Server-side stopgap until then: wipe-and-reseed the whole deployment with
`docker compose down -v && docker compose up -d` (destroys ALL data including
the admin realm; the admin account is re-created from ADMIN_EMAIL /
ADMIN_PASSWORD on first boot).

Configuration comes from flags or env; no server address or credential is
hardcoded: HERALD_BASE_URL, HERALD_FRONTEND_URL, HERALD_ADMIN_EMAIL,
HERALD_ADMIN_PASSWORD.
"""

import argparse
import base64
import hashlib
import json
import os
import secrets
import sys
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timedelta, timezone

ADMIN_REALM_DEFAULT = "admin"
ADMIN_CLIENT_ID_DEFAULT = "admin-web-console"
FIRST_PARTY_CALLBACK_PATH = "/callback"  # backend api-oauth/src/token.rs:36
PAGE_SIZE = 100
# Sort values use the API's snake_case column names
# (GET /api/realms/paginated docs: realm_id, name, created_at, updated_at).
SORT_BY = "created_at"


def http_request(
    method: str,
    url: str,
    *,
    token: str | None = None,
    payload: dict | bytes | None = None,
    form: bool = False,
) -> tuple[int, dict | str]:
    headers = {"Accept": "application/json"}
    data = None
    if payload is not None:
        if form:
            headers["Content-Type"] = "application/x-www-form-urlencoded"
            data = payload if isinstance(payload, bytes) else urllib.parse.urlencode(payload).encode()
        else:
            headers["Content-Type"] = "application/json"
            data = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            body = resp.read().decode()
            status = resp.status
    except urllib.error.HTTPError as e:
        body = e.read().decode()
        status = e.code
    try:
        return status, json.loads(body)
    except json.JSONDecodeError:
        return status, body


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="List (and attempt to delete) expired non-admin realms on a Herald deployment",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=__doc__,
    )
    parser.add_argument(
        "--base-url",
        default=os.environ.get("HERALD_BASE_URL"),
        help="Deployment API root, e.g. https://auth.example.com (or env HERALD_BASE_URL)",
    )
    parser.add_argument(
        "--frontend-url",
        default=os.environ.get("HERALD_FRONTEND_URL"),
        help="Deployment's configured [frontend] url; redirect_uri is its /callback "
        "(or env HERALD_FRONTEND_URL)",
    )
    parser.add_argument(
        "--admin-realm",
        default=ADMIN_REALM_DEFAULT,
        help=f"Admin realm id (default: {ADMIN_REALM_DEFAULT})",
    )
    parser.add_argument(
        "--admin-email",
        default=os.environ.get("HERALD_ADMIN_EMAIL"),
        help="Admin login email (or env HERALD_ADMIN_EMAIL)",
    )
    parser.add_argument(
        "--admin-password",
        default=os.environ.get("HERALD_ADMIN_PASSWORD"),
        help="Admin login password (or env HERALD_ADMIN_PASSWORD)",
    )
    parser.add_argument(
        "--client-id",
        default=ADMIN_CLIENT_ID_DEFAULT,
        help=f"First-party Client App id used for login and OAuth (default: {ADMIN_CLIENT_ID_DEFAULT})",
    )
    parser.add_argument(
        "--max-age-hours",
        type=float,
        default=24.0,
        help="Realms older than this many hours are reset candidates (default: 24)",
    )
    parser.add_argument(
        "--execute",
        action="store_true",
        help="Attempt deletion of each candidate (default: read-only dry run)",
    )
    parser.add_argument("--json", action="store_true", help="Machine-readable JSON summary")
    args = parser.parse_args()

    missing = [
        name
        for name, value in (
            ("--base-url/HERALD_BASE_URL", args.base_url),
            ("--frontend-url/HERALD_FRONTEND_URL", args.frontend_url),
            ("--admin-email/HERALD_ADMIN_EMAIL", args.admin_email),
            ("--admin-password/HERALD_ADMIN_PASSWORD", args.admin_password),
        )
        if not value
    ]
    if missing:
        parser.error("missing required config: " + ", ".join(missing))
    return args


def first_party_token(args: argparse.Namespace) -> str:
    base = args.base_url.rstrip("/")
    callback = args.frontend_url.rstrip("/") + FIRST_PARTY_CALLBACK_PATH
    state = secrets.token_urlsafe(24)
    verifier = secrets.token_urlsafe(48)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()

    seed_query = urllib.parse.urlencode(
        {
            "response_type": "code",
            "client_id": args.client_id,
            "redirect_uri": callback,
            "state": state,
            "code_challenge": challenge,
            "code_challenge_method": "S256",
        }
    )
    status, body = http_request(
        "GET",
        f"{base}/api/oauth/{args.admin_realm}/authorize?{seed_query}",
    )
    # urllib follows the 302 to the console SPA; any 2xx/3xx outcome means the
    # state was seeded — a 4xx means bad params (client, redirect, ...).
    if status >= 400:
        detail = body if isinstance(body, str) else json.dumps(body)[:200]
        print(f"ERROR: authorize seed failed (HTTP {status}): {detail}", file=sys.stderr)
        sys.exit(1)

    status, body = http_request(
        "POST",
        f"{base}/api/auth/{args.admin_realm}/login",
        payload={
            "clientId": args.client_id,
            "email": args.admin_email,
            "password": args.admin_password,
            "oauthClientId": args.client_id,
            "redirectUri": callback,
            "state": state,
        },
    )
    if status != 200 or not isinstance(body, dict):
        detail = body if isinstance(body, str) else json.dumps(body)[:200]
        print(f"ERROR: admin login failed (HTTP {status}): {detail}", file=sys.stderr)
        sys.exit(1)
    redirect_to = body.get("redirectTo") or ""
    query = urllib.parse.parse_qs(urllib.parse.urlparse(redirect_to).query)
    code = (query.get("code") or [""])[0]
    if body.get("consentRequired") or not code:
        print(
            "ERROR: login did not return an authorization code "
            f"(consentRequired={body.get('consentRequired')}); consent flows are not scripted.",
            file=sys.stderr,
        )
        sys.exit(1)

    status, body = http_request(
        "POST",
        f"{base}/api/oauth/{args.admin_realm}/token",
        form=True,
        payload={
            "grant_type": "authorization_code",
            "code": code,
            "redirect_uri": callback,
            "client_id": args.client_id,
            "code_verifier": verifier,
        },
    )
    if status != 200 or not isinstance(body, dict) or "access_token" not in body:
        detail = body if isinstance(body, str) else json.dumps(body)[:200]
        print(f"ERROR: token exchange failed (HTTP {status}): {detail}", file=sys.stderr)
        sys.exit(1)
    return body["access_token"]


def list_realms(args: argparse.Namespace, token: str) -> list[dict]:
    base = args.base_url.rstrip("/")
    realms: list[dict] = []
    page = 0
    while True:
        url = (
            f"{base}/api/realms/paginated"
            f"?page={page}&pageSize={PAGE_SIZE}&sortBy={SORT_BY}&sortOrder=desc"
        )
        status, body = http_request("GET", url, token=token)
        if status != 200 or not isinstance(body, dict) or "items" not in body:
            detail = body if isinstance(body, str) else json.dumps(body)[:200]
            print(f"ERROR: listing realms failed (HTTP {status}): {detail}", file=sys.stderr)
            sys.exit(1)
        realms.extend(body["items"])
        # camelCase envelope: {"items": [...], "page": n, "pageSize": n, "total": n}
        if len(realms) >= int(body.get("total", 0)) or not body["items"]:
            break
        page += 1
    return realms


def parse_created_at(raw: str) -> datetime:
    return datetime.fromisoformat(raw.replace("Z", "+00:00"))


def main() -> int:
    args = parse_args()
    base = args.base_url.rstrip("/")

    token = first_party_token(args)
    realms = list_realms(args, token)

    cutoff = datetime.now(timezone.utc) - timedelta(hours=args.max_age_hours)
    candidates = [
        {
            "id": r["id"],
            "name": r.get("name"),
            "createdAt": r.get("createdAt"),
        }
        for r in realms
        if r["id"] != args.admin_realm
        and r.get("createdAt")
        and parse_created_at(r["createdAt"]) < cutoff
    ]

    if args.json:
        print(
            json.dumps(
                {
                    "base_url": base,
                    "total_realms": len(realms),
                    "candidates": candidates,
                    "executed": args.execute,
                    "deleted": [],
                }
            )
        )
    else:
        print(f"Server: {base}")
        print(f"Realms total: {len(realms)}, candidates older than {args.max_age_hours}h: {len(candidates)}")
        for c in candidates:
            print(f"  - {c['id']}  (created {c['createdAt']}, name: {c['name']})")
        if not args.execute:
            print("Dry run (read-only). Pass --execute to attempt deletion.")

    if not args.execute:
        return 0

    # --execute: attempt deletion. No surface exposes realm deletion as of
    # v0.8.3 (see module docstring), so expect refusals here; report each one.
    deleted: list[str] = []
    refused: list[tuple[str, int, str]] = []
    for c in candidates:
        status, body = http_request("DELETE", f"{base}/api/realms/{c['id']}", token=token)
        detail = body if isinstance(body, str) else json.dumps(body)[:200]
        print(f"DELETE {c['id']} -> HTTP {status}: {detail}")
        if status in (200, 202, 204):
            deleted.append(c["id"])
        else:
            refused.append((c["id"], status, detail))

    if refused and not deleted:
        print(
            "\nGAP: realm deletion is not supported by the API (all "
            f"{len(refused)} attempts refused). See scripts/online-demo-reset.py "
            "docstring for the verified evidence and the stopgap (server-side "
            "wipe-and-reseed).",
            file=sys.stderr,
        )
        return 2
    if refused:
        print(f"\nPartial: deleted {len(deleted)}, refused {len(refused)}.", file=sys.stderr)
        return 2
    print(f"\nDeleted {len(deleted)} realm(s).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
