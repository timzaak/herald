// Centralized security and operational defaults for the Herald backend.
// All crates should import from here rather than defining local constants.

pub const DEFAULT_OAUTH_CODE_TTL_SECONDS: u64 = 600;
pub const DEFAULT_LOGIN_CHALLENGE_TTL_SECONDS: u64 = 300;

pub const TOTP_MAX_FAILURES: i64 = 5;
pub const TOTP_LOCKOUT_SECONDS: u64 = 900;
/// One-time-code replay window for the shared `totp:last_code:{user}` Redis
/// record (login ceremony + re-auth): 2 minutes spans 4 TOTP time steps, so
/// previous-step codes age out while same-step replays stay blocked.
pub const TOTP_REPLAY_WINDOW_SECONDS: u64 = 120;

/// Maximum verification attempts before a code is invalidated and must be
/// re-sent. Matches `StoredOtp.max_attempts` written by the send handler.
pub const OTP_MAX_ATTEMPTS: i64 = 5;
/// TTL of a stored OTP code (seconds). Redis `EX` on `emailotp:{realm}:{email}`.
pub const OTP_CODE_TTL_SECONDS: u64 = 300;
// Rate limits: (max_requests, window_seconds) — matches `rate_limit_hit` params.
/// Passwordless login behind one NAT IP: several users may request codes in
/// the same minute; the per-mailbox cap stays the mail-cost bound.
pub const OTP_SEND_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const OTP_SEND_EMAIL_RATE_LIMIT: (i64, usize) = (2, 60);
pub const OTP_VERIFY_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const OTP_VERIFY_EMAIL_RATE_LIMIT: (i64, usize) = (5, 60);

/// Max attempts before an SMS code is invalidated; snapshotted into the
/// stored OTP payload at write time.
pub const SMS_OTP_MAX_ATTEMPTS: i64 = 5;
/// TTL (seconds) of a stored SMS OTP code, shared by the login, bind and
/// admin-rebind code families.
pub const SMS_OTP_CODE_TTL_SECONDS: u64 = 300;
// Rate limits: (max_requests, window_seconds). SMS has direct monetary cost,
// so send budgets are tighter than the email family.
/// Per-IP login-code send; tighter than email (10,60) because each request
/// can mint a paid SMS.
pub const SMS_OTP_SEND_IP_RATE_LIMIT: (i64, usize) = (5, 60);
/// Per-phone login-code send; doubles as the unified per-(realm, phone)
/// budget applied to `unified_sms_budget_key` across ALL send paths — the
/// platform-level monetary cost bound.
pub const SMS_OTP_SEND_PHONE_RATE_LIMIT: (i64, usize) = (1, 60);
/// Verify has no monetary cost, so it matches the email family.
pub const SMS_OTP_VERIFY_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const SMS_OTP_VERIFY_PHONE_RATE_LIMIT: (i64, usize) = (5, 60);
pub const SMS_BIND_SEND_IP_RATE_LIMIT: (i64, usize) = (5, 60);
pub const SMS_BIND_CONFIRM_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const SMS_ADMIN_REBIND_SEND_IP_RATE_LIMIT: (i64, usize) = (5, 60);
/// Confirm paths need a per-request throttle beyond the attempt counter;
/// without one, code guessing is bounded only by the resend budget.
pub const SMS_ADMIN_REBIND_CONFIRM_IP_RATE_LIMIT: (i64, usize) = (10, 60);
/// Admin test-SMS budget. Email test is 3/60; SMS has direct cost → 1/60.
pub const SMS_TEST_SEND_USER_RATE_LIMIT: (i64, usize) = (1, 60);
/// Applied before parsing: the raw value lands in Redis rate-limit keys, so
/// unbounded input is a keyspace-DoS vector.
pub const PHONE_INPUT_MAX_LEN: usize = 32;

/// Shared by ALL send paths: an inline `format!` drifting from this format
/// silently splits the platform-level cost bound.
pub fn unified_sms_budget_key(realm_id: &str, e164: &str) -> String {
    format!("rl:sms:send:realm:{realm_id}:phone:{e164}")
}

/// Per-IP ceiling for the login entrances (password / LDAP / passkey).
/// Matches the 30/min family of the other unauthenticated entrances
/// (/authorize, /token, discovery) so an office NAT's morning login burst
/// is not blocked; the per-identifier limit below is the brute-force bound.
pub const LOGIN_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// Per-account (email/username) login throttle — OWASP recommends counting
/// per account, not per IP. Industry anchors: ANSSI/Keycloak practice 5
/// failures, PCI-DSS 6, Auth0 10/min per user, Entra smart lockout 10
/// failures → 60s. 5/min is the conservative end of that 5–10 band: a human
/// typist gets five attempts per minute while online brute force stays
/// bounded (each attempt also pays bcrypt cost 12 and, where configured,
/// Turnstile).
pub const LOGIN_IDENTIFIER_RATE_LIMIT: (i64, usize) = (5, 60);

/// Org onboarding / classroom signups happen behind one NAT IP; the
/// per-email cap below stays the anti-bombing bound.
pub const REGISTER_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const REGISTER_EMAIL_RATE_LIMIT: (i64, usize) = (5, 60);

pub const RESET_PASSWORD_REQUEST_IP_RATE_LIMIT: (i64, usize) = (5, 60);
pub const RESET_PASSWORD_REQUEST_EMAIL_RATE_LIMIT: (i64, usize) = (5, 60);
pub const RESET_PASSWORD_CONFIRM_IP_RATE_LIMIT: (i64, usize) = (5, 60);

pub const VERIFY_EMAIL_CONFIRM_IP_RATE_LIMIT: (i64, usize) = (5, 60);
pub const VERIFY_EMAIL_TRIGGER_IP_RATE_LIMIT: (i64, usize) = (5, 60);
pub const VERIFY_EMAIL_TRIGGER_EMAIL_RATE_LIMIT: (i64, usize) = (5, 60);
pub const CHANGE_EMAIL_REQUEST_IP_RATE_LIMIT: (i64, usize) = (1, 120);
pub const CHANGE_EMAIL_REQUEST_EMAIL_RATE_LIMIT: (i64, usize) = (1, 120);
pub const CHANGE_EMAIL_CONFIRM_IP_RATE_LIMIT: (i64, usize) = (5, 60);

/// Max age (seconds, measured from the browser family's login time — not the
/// refresh-rotated access token's issue time) of a session allowed to use the
/// no-reauth "bind first real email" path for placeholder-email accounts.
/// Those accounts own none of the reauth factors (no password/TOTP/passkey),
/// so session freshness is the compensating control: an older or unknown-age
/// session must re-run a login ceremony before it may attach a mailbox.
pub const PLACEHOLDER_EMAIL_BIND_SESSION_MAX_AGE_SECONDS: i64 = 900;

/// Same-IP 24h cap on self-service realm provisioning. The counter is
/// incremented after validation + human verification pass, before
/// `create_realm`, and is not rolled back on provisioning failure.
pub const SIGNUP_IP_RATE_LIMIT: (i64, usize) = (2, 86_400);
/// Pre-signup mailbox-verification code issuance limits (per IP / per
/// mailbox). (1, 120) matches CHANGE_EMAIL_REQUEST_*: every allowed request
/// costs one outbound mail to an unverified address on a fully
/// unauthenticated endpoint that deliberately skips Turnstile (rate limiting
/// is the only anti-bombing defense), so the budget is one code per mailbox
/// every two minutes — resend is newest-wins, no burst.
pub const SIGNUP_CODE_REQUEST_IP_RATE_LIMIT: (i64, usize) = (1, 120);
pub const SIGNUP_CODE_REQUEST_EMAIL_RATE_LIMIT: (i64, usize) = (1, 120);

pub const TOTP_VERIFY_USER_RATE_LIMIT: (i64, usize) = (5, 60);
pub const TOTP_VERIFY_IP_RATE_LIMIT: (i64, usize) = (10, 60);

pub const REAUTH_VERIFY_USER_RATE_LIMIT: (i64, usize) = (5, 60);
pub const REAUTH_VERIFY_IP_RATE_LIMIT: (i64, usize) = (10, 60);

/// Per-user cap on passkey registration/management calls (authenticated
/// entrance).
pub const PASSKEY_USER_RATE_LIMIT: (i64, usize) = (5, 60);

/// Anonymous WeChat webhook ingress (per IP per realm). The handler reaches
/// the WeChat Pay client (and possibly a platform-cert download) BEFORE the
/// inbound signature is verified, so ingress must be bounded independently of
/// signature validity.
pub const WECHAT_WEBHOOK_IP_RATE_LIMIT: (i64, usize) = (30, 60);

pub const BROWSER_REFRESH_ABSOLUTE_TTL_MIN_SECONDS: i32 = 86_400;
pub const BROWSER_REFRESH_ABSOLUTE_TTL_MAX_SECONDS: i32 = 7_776_000;

/// bcrypt cost factor. Kept in sync with `bcrypt::DEFAULT_COST` so the
/// single centralized constant is the source of truth for all hashing
/// call sites (do not call `bcrypt::DEFAULT_COST` directly).
pub const DEFAULT_BCRYPT_COST: u32 = 12;

/// Valid bcrypt hash (cost 12) of an unguessable marker string. Login burns a
/// verification against it whenever the submitted identifier does not resolve
/// to a stored password, so the unknown-identifier path pays the same bcrypt
/// cost as the known-identifier path. Without it, response latency acts as a
/// user-enumeration oracle even when the error messages are identical.
pub const DUMMY_BCRYPT_HASH: &str = "$2b$12$B2i4fbJ4ISySJJSPyi13iu4.LRUsShzTJ1o/EQfjfk8VAgFYtv99K";

/// TTL of emailed verify-email / reset-password / change-email codes
/// (seconds). Rows older than this are treated as invalid at lookup time —
/// an emailed link must not stay usable forever.
pub const EMAIL_VERIFICATION_CODE_TTL_SECONDS: u64 = 1800;

/// TCP/TLS connection establishment timeout for the LDAP directory adapter.
/// Bounded so an unreachable directory fails fast instead of hanging the
/// login request.
pub const LDAP_CONNECT_TIMEOUT_SECONDS: u64 = 5;
/// Hard wall-clock budget for the entire search-then-bind sequence
/// (connect + service bind + search + user bind). Exceeding it fails the
/// login as `directory_unavailable` (503) rather than pinning request
/// workers on a slow directory.
pub const LDAP_TIMEOUT_SECONDS: u64 = 10;

pub const DEFAULT_HTTP_CLIENT_TIMEOUT_SECS: u64 = 30;
pub const DEFAULT_HTTP_CLIENT_CONNECT_TIMEOUT_SECS: u64 = 10;

pub const OAUTH_STATE_TTL_SECONDS: u64 = 300;
pub const OAUTH_STATE_VALIDATION_TIMEOUT_SECONDS: i64 = 300;

/// Per-IP rate limits for unauthenticated OAuth endpoints that perform
/// upstream I/O (JWKS fetch / WeChat code2session) or unbounded state writes
/// per request. Without a cap, each request costs the server an outbound
/// HTTPS call or a Redis write (amplification / Redis-filler DoS).
pub const OAUTH_UPSTREAM_LOGIN_IP_RATE_LIMIT: (i64, usize) = (10, 60);
/// /authorize seeds OAuth state in Redis and does a client_app DB read per
/// request; allowed a higher ceiling since legitimate SPAs hit it per login.
pub const OAUTH_AUTHORIZE_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// /token does a Redis GETDEL plus client_app/user DB reads per request;
/// same ceiling as /authorize so an unauthenticated code flood cannot
/// hammer Redis/DB at network speed.
pub const OAUTH_TOKEN_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// MCP pass-through client registration (DEC-mcp-server-007) is stateless —
/// every valid call returns the same preset public client — so the cap only
/// needs to bound response amplification; same ceiling family as the other
/// unauthenticated OAuth entrances.
pub const MCP_CLIENT_REGISTRATION_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const DEVICE_AUTHORIZE_IP_RATE_LIMIT: (i64, usize) = (10, 60);

pub const DEFAULT_JWT_EXPIRATION_SECONDS: i64 = 7 * 24 * 60 * 60;

pub const DEVICE_CODE_TTL_SECONDS: u64 = 900;
pub const DEVICE_CODE_DEFAULT_INTERVAL_SECONDS: i64 = 5;
pub const DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS: i64 = 5;
pub const DEVICE_CODE_USER_CODE_LENGTH: usize = 8;
pub const DEVICE_CODE_USER_CODE_ALPHABET: &str = "BCDFGHJKMNPQRSTVWXYZ";

/// id_token lifetime. Short on purpose: the token only needs to cover the
/// client's post-exchange validation window, and a short window bounds replay
/// value without a revocation surface.
pub const OIDC_ID_TOKEN_TTL_SECONDS: i64 = 600;
/// Overlap period during which a rotated-away signing key stays published in
/// JWKS so tokens signed before rotation remain verifiable.
pub const OIDC_SIGNING_KEY_RETENTION_SECONDS: i64 = 7 * 24 * 3600;
pub const OAUTH_DISCOVERY_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const OAUTH_JWKS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const TURNSTILE_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const OAUTH_USERINFO_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// Anonymous OTP-enablement status GETs answer before any authentication
/// (one realm_config Postgres read each), so they carry the same per-IP cap
/// as the sibling anonymous public GETs (discovery/JWKS/turnstile-status):
/// they must not be probed at scale.
pub const EMAIL_OTP_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const PHONE_LOGIN_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// registration_status / ldap_status / passkey_status are the
/// same family (anonymous pre-auth status GETs, one DB read each) and were
/// the only members missing the cap — added to match the siblings above.
pub const REGISTRATION_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const LDAP_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const PASSKEY_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// Size bound for the optional authorize `scope`/`nonce` parameters. The
/// values are stored verbatim in the Redis OAuth state, so without a bound
/// they double as a Redis-storage write primitive.
pub const OAUTH_AUTHORIZE_EXTRA_PARAM_MAX_BYTES: usize = 4096;
/// Cache-Control max-age for the public discovery/JWKS responses. Safe with
/// rotation: a client hitting an unknown `kid` refetches JWKS per standard
/// behavior, so the cached document cannot make verification fail.
pub const OIDC_PUBLIC_CACHE_MAX_AGE_SECONDS: u32 = 300;

/// Byte cap on a CIMD client_id string. A client_id is an https URL; the
/// cap keeps it out of Redis-key / log-injection territory and bounds the
/// derived metadata URL before any validation runs.
pub const CIMD_CLIENT_ID_MAX_BYTES: usize = 512;
/// Per-IP CIMD metadata fetch budget: one authorize attempt costs at most
/// one outbound fetch, and honest clients cache their own metadata, so a
/// small fixed budget bounds the SSRF-hardened outbound surface.
pub const CIMD_FETCH_IP_RATE_LIMIT: (i64, usize) = (10, 60);
/// Per-realm CIMD fetch budget — bounds aggregate outbound calls when many
/// users of one realm authorize CIMD clients in a burst.
pub const CIMD_FETCH_REALM_RATE_LIMIT: (i64, usize) = (30, 60);
/// Total wall-clock budget for one CIMD metadata fetch (connect + TLS +
/// response). Exceeding it fails the client validation; no retries.
pub const CIMD_FETCH_TIMEOUT_SECONDS: u64 = 5;
/// Hard size cap on a metadata document response body.
pub const CIMD_DOC_MAX_BYTES: usize = 64 * 1024;
/// Max `redirect_uris` entries a metadata document may declare; every entry
/// must exact-match the authorize request's callback anyway.
pub const CIMD_REDIRECT_URIS_MAX: usize = 8;
/// Default positive-cache TTL when the document declares no Cache-Control.
pub const CIMD_SUCCESS_CACHE_TTL_SECONDS: u64 = 300;
/// Ceiling on the positive-cache TTL even when the document asks for a
/// longer max-age — stale-client recovery must stay bounded.
pub const CIMD_SUCCESS_CACHE_MAX_TTL_SECONDS: u64 = 86_400;
/// Negative-cache TTL after a failed fetch: repeated authorize attempts
/// against a broken CIMD origin must not turn Herald into a fetch
/// amplifier.
pub const CIMD_NEGATIVE_CACHE_TTL_SECONDS: u64 = 60;
/// Byte cap on a whitelist entry's resource URI (RFC 8707 target string).
pub const EXTERNAL_MCP_RESOURCE_URI_MAX_BYTES: usize = 2048;
/// Max scope tokens per whitelist entry.
pub const EXTERNAL_MCP_RESOURCE_SCOPE_MAX_COUNT: usize = 32;
/// Byte cap per scope token (RFC 6749 §3.3: 1*(*VCHAR / %x21 / %x23-5B /
/// %x5D-7E / %x2D); the tighter byte cap bounds storage and JWT size).
pub const EXTERNAL_MCP_RESOURCE_SCOPE_TOKEN_MAX_BYTES: usize = 128;

#[cfg(test)]
mod tests {
    use super::*;

    // WHY: the same-IP signup quota is a P0 acceptance value (realm-create
    // DEC-011 anti-abuse economics: an automated actor gets at most two
    // realms per IP per day). The constant has no other executable anchor,
    // so silently loosening (or tightening) it would change platform abuse
    // posture with no failing test.
    #[test]
    fn signup_ip_quota_is_two_realms_per_24h() {
        assert_eq!(SIGNUP_IP_RATE_LIMIT, (2, 86_400));
    }

    // WHY: the signup email-code issuance budget (1 per 120s per IP and per
    // mailbox) bounds outbound mail to unverified addresses on the
    // unauthenticated code sender — the only defense there since that
    // endpoint deliberately skips Turnstile. Silently loosening it would
    // reopen a mail-bombing vector with no failing test.
    #[test]
    fn signup_code_request_limits_are_one_per_two_minutes() {
        assert_eq!(SIGNUP_CODE_REQUEST_IP_RATE_LIMIT, (1, 120));
        assert_eq!(SIGNUP_CODE_REQUEST_EMAIL_RATE_LIMIT, (1, 120));
    }

    // WHY: the login throttles are the platform's primary online brute-force
    // bound, tuned against industry anchors (Auth0 10/min per user, Entra
    // smart lockout 10 failures → 60s, ANSSI/Keycloak practice 5 failures,
    // PCI-DSS 6 → 30min lock): per-identifier sits at the conservative end
    // of the 5–10/min band, and the per-IP ceiling matches the 30/min family
    // shared by the unauthenticated OAuth entrances so an office NAT's
    // morning burst is not blocked. Register and OTP-send per-IP budgets
    // carry the same NAT rationale; their per-mailbox caps remain the
    // mail-cost bound. Silently loosening any of these reopens brute-force
    // or mail-bombing surface with no failing test.
    #[test]
    fn auth_rate_limits_keep_reviewed_thresholds() {
        assert_eq!(LOGIN_IP_RATE_LIMIT, (30, 60));
        assert_eq!(LOGIN_IDENTIFIER_RATE_LIMIT, (5, 60));
        assert_eq!(REGISTER_IP_RATE_LIMIT, (10, 60));
        assert_eq!(OTP_SEND_IP_RATE_LIMIT, (10, 60));
        assert_eq!(PASSKEY_USER_RATE_LIMIT, (5, 60));
    }

    // WHY: every SMS send has direct monetary cost — budgets are tighter
    // than email, and the per-(realm, phone) limit is the platform-level
    // cost bound. Loosening any reopens SMS-bombing / billing exposure
    // with no failing test.
    #[test]
    fn sms_rate_limits_keep_reviewed_thresholds() {
        assert_eq!(SMS_OTP_SEND_IP_RATE_LIMIT, (5, 60));
        // The per-phone limit doubles as the unified cross-path budget.
        assert_eq!(SMS_OTP_SEND_PHONE_RATE_LIMIT, (1, 60));
        assert_eq!(SMS_OTP_MAX_ATTEMPTS, 5);
        assert_eq!(SMS_OTP_CODE_TTL_SECONDS, 300);
        assert_eq!(SMS_TEST_SEND_USER_RATE_LIMIT, (1, 60));
        assert_eq!(SMS_BIND_SEND_IP_RATE_LIMIT, (5, 60));
        assert_eq!(SMS_BIND_CONFIRM_IP_RATE_LIMIT, (10, 60));
        assert_eq!(SMS_ADMIN_REBIND_SEND_IP_RATE_LIMIT, (5, 60));
        assert_eq!(SMS_ADMIN_REBIND_CONFIRM_IP_RATE_LIMIT, (10, 60));
        assert_eq!(PHONE_INPUT_MAX_LEN, 32);
    }

    // WHY: the unified budget only holds while every send path addresses the
    // SAME key — this format is the contract across four handlers in three
    // crates; a change must be conscious, not a silent budget split.
    #[test]
    fn unified_sms_budget_key_is_realm_and_phone_scoped() {
        assert_eq!(
            unified_sms_budget_key("r1", "+8613800138000"),
            "rl:sms:send:realm:r1:phone:+8613800138000"
        );
        assert_ne!(
            unified_sms_budget_key("r1", "+8613800138000"),
            unified_sms_budget_key("r2", "+8613800138000")
        );
    }

    // WHY: the id_token TTL and the key retention window are protocol-facing
    // security values — changing either silently alters the replay window or
    // how long pre-rotation tokens stay verifiable. The rate-limit trio and
    // cache age shape the public endpoint abuse posture. Pin them so any
    // adjustment is a conscious, reviewed change.
    #[test]
    fn oidc_layer_constants_keep_pinned_values() {
        assert_eq!(OIDC_ID_TOKEN_TTL_SECONDS, 600);
        assert_eq!(OIDC_SIGNING_KEY_RETENTION_SECONDS, 7 * 24 * 3600);
        assert_eq!(OAUTH_DISCOVERY_IP_RATE_LIMIT, (30, 60));
        assert_eq!(OAUTH_JWKS_IP_RATE_LIMIT, (30, 60));
        assert_eq!(OAUTH_USERINFO_IP_RATE_LIMIT, (30, 60));
        assert_eq!(OAUTH_AUTHORIZE_EXTRA_PARAM_MAX_BYTES, 4096);
        assert_eq!(OIDC_PUBLIC_CACHE_MAX_AGE_SECONDS, 300);
    }

    // WHY: the CIMD fetch budgets, cache TTLs and size bounds are the abuse
    // posture of Herald's outbound CIMD fetch surface: loosening any of
    // them widens SSRF/fetch-amplification exposure with no other
    // executable anchor. The resource whitelist bounds shape JWT
    // (audience + scope claim) size and the state-storage write face.
    #[test]
    fn cimd_and_external_resource_constants_keep_pinned_values() {
        assert_eq!(CIMD_CLIENT_ID_MAX_BYTES, 512);
        assert_eq!(CIMD_FETCH_IP_RATE_LIMIT, (10, 60));
        assert_eq!(CIMD_FETCH_REALM_RATE_LIMIT, (30, 60));
        assert_eq!(CIMD_FETCH_TIMEOUT_SECONDS, 5);
        assert_eq!(CIMD_DOC_MAX_BYTES, 64 * 1024);
        assert_eq!(CIMD_REDIRECT_URIS_MAX, 8);
        assert_eq!(CIMD_SUCCESS_CACHE_TTL_SECONDS, 300);
        assert_eq!(CIMD_SUCCESS_CACHE_MAX_TTL_SECONDS, 86_400);
        assert_eq!(CIMD_NEGATIVE_CACHE_TTL_SECONDS, 60);
        assert_eq!(EXTERNAL_MCP_RESOURCE_URI_MAX_BYTES, 2048);
        assert_eq!(EXTERNAL_MCP_RESOURCE_SCOPE_MAX_COUNT, 32);
        assert_eq!(EXTERNAL_MCP_RESOURCE_SCOPE_TOKEN_MAX_BYTES, 128);
    }
}
