// Centralized security/operational defaults — import from here, don't define local copies.

pub const DEFAULT_OAUTH_CODE_TTL_SECONDS: u64 = 600;
pub const DEFAULT_LOGIN_CHALLENGE_TTL_SECONDS: u64 = 300;

pub const TOTP_MAX_FAILURES: i64 = 5;
pub const TOTP_LOCKOUT_SECONDS: u64 = 900;
/// Replay window for the shared `totp:last_code:{user}` Redis record: 2 min spans 4 TOTP steps —
/// previous-step codes age out while same-step replays stay blocked.
pub const TOTP_REPLAY_WINDOW_SECONDS: u64 = 120;

/// Max verification attempts before the code is invalidated (matches `StoredOtp.max_attempts` at send time)
pub const OTP_MAX_ATTEMPTS: i64 = 5;
/// TTL of a stored OTP code (seconds). Redis `EX` on `emailotp:{realm}:{email}`.
pub const OTP_CODE_TTL_SECONDS: u64 = 300;
// Rate limits: (max_requests, window_seconds) — matches `rate_limit_hit` params.
/// Several users may share one NAT IP; the per-mailbox cap stays the mail-cost bound
pub const OTP_SEND_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const OTP_SEND_EMAIL_RATE_LIMIT: (i64, usize) = (2, 60);
pub const OTP_VERIFY_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const OTP_VERIFY_EMAIL_RATE_LIMIT: (i64, usize) = (5, 60);

/// Max attempts before an SMS code is invalidated; snapshotted into the stored OTP payload at write time
pub const SMS_OTP_MAX_ATTEMPTS: i64 = 5;
/// TTL (seconds) of a stored SMS OTP code, shared by the login, bind and admin-rebind code families
pub const SMS_OTP_CODE_TTL_SECONDS: u64 = 300;
// Rate limits: (max_requests, window_seconds). SMS has direct monetary cost → tighter send budgets than email.
/// Tighter than email (10,60): each request can mint a paid SMS
pub const SMS_OTP_SEND_IP_RATE_LIMIT: (i64, usize) = (5, 60);
/// Doubles as the unified per-(realm, phone) budget (`unified_sms_budget_key`) across ALL send paths —
/// the platform-level monetary cost bound.
pub const SMS_OTP_SEND_PHONE_RATE_LIMIT: (i64, usize) = (1, 60);
pub const SMS_OTP_VERIFY_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const SMS_OTP_VERIFY_PHONE_RATE_LIMIT: (i64, usize) = (5, 60);
pub const SMS_BIND_SEND_IP_RATE_LIMIT: (i64, usize) = (5, 60);
pub const SMS_BIND_CONFIRM_IP_RATE_LIMIT: (i64, usize) = (10, 60);
pub const SMS_ADMIN_REBIND_SEND_IP_RATE_LIMIT: (i64, usize) = (5, 60);
/// Per-request throttle beyond the attempt counter; without it guessing is bounded only by the resend budget
pub const SMS_ADMIN_REBIND_CONFIRM_IP_RATE_LIMIT: (i64, usize) = (10, 60);
/// Admin test-SMS budget. Email test is 3/60; SMS has direct cost → 1/60.
pub const SMS_TEST_SEND_USER_RATE_LIMIT: (i64, usize) = (1, 60);
/// Applied before parsing: the raw value lands in Redis rate-limit keys — unbounded input is a keyspace-DoS vector
pub const PHONE_INPUT_MAX_LEN: usize = 32;

/// ALL send paths must use this exact format — an inline `format!` drifting silently splits the platform cost bound
pub fn unified_sms_budget_key(realm_id: &str, e164: &str) -> String {
    format!("rl:sms:send:realm:{realm_id}:phone:{e164}")
}

/// Matches the 30/min family of the other unauthenticated entrances so an office NAT's morning
/// login burst is not blocked; the per-identifier limit below is the brute-force bound.
pub const LOGIN_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// Per-account throttle — OWASP: count per account, not per IP. Industry anchors (ANSSI/Keycloak 5,
/// Auth0 10/min, Entra 10→60s) put 5/min at the conservative end: human-typist usable, brute force bounded.
pub const LOGIN_IDENTIFIER_RATE_LIMIT: (i64, usize) = (5, 60);

/// Org onboarding/classroom signups happen behind one NAT IP; the per-email cap stays the anti-bombing bound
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

/// Max age (measured from the family's login time, not the refresh-rotated issue time) for the
/// no-reauth "bind first real email" path. Placeholder-email accounts own no reauth factor, so
/// session freshness is the compensating control.
pub const PLACEHOLDER_EMAIL_BIND_SESSION_MAX_AGE_SECONDS: i64 = 900;

/// Same-IP 24h cap on self-service realm provisioning; incremented before `create_realm`, not rolled back on failure
pub const SIGNUP_IP_RATE_LIMIT: (i64, usize) = (2, 86_400);
/// (1,120) matches CHANGE_EMAIL_REQUEST_*: one outbound mail to an unverified address per request on
/// a fully unauthenticated endpoint that deliberately skips Turnstile — rate limiting is the only defense.
pub const SIGNUP_CODE_REQUEST_IP_RATE_LIMIT: (i64, usize) = (1, 120);
pub const SIGNUP_CODE_REQUEST_EMAIL_RATE_LIMIT: (i64, usize) = (1, 120);

pub const TOTP_VERIFY_USER_RATE_LIMIT: (i64, usize) = (5, 60);
pub const TOTP_VERIFY_IP_RATE_LIMIT: (i64, usize) = (10, 60);

pub const REAUTH_VERIFY_USER_RATE_LIMIT: (i64, usize) = (5, 60);
pub const REAUTH_VERIFY_IP_RATE_LIMIT: (i64, usize) = (10, 60);

/// Per-user cap on passkey registration/management calls (authenticated entrance)
pub const PASSKEY_USER_RATE_LIMIT: (i64, usize) = (5, 60);

/// Anonymous WeChat webhook ingress (per IP per realm): the handler reaches the WeChat Pay client
/// before the inbound signature is verified, so ingress must be bounded independently of signature validity.
pub const WECHAT_WEBHOOK_IP_RATE_LIMIT: (i64, usize) = (30, 60);

pub const BROWSER_REFRESH_ABSOLUTE_TTL_MIN_SECONDS: i32 = 86_400;
pub const BROWSER_REFRESH_ABSOLUTE_TTL_MAX_SECONDS: i32 = 7_776_000;

/// bcrypt cost factor; the centralized constant is the source of truth for all hashing call sites (don't call `bcrypt::DEFAULT_COST` directly)
pub const DEFAULT_BCRYPT_COST: u32 = 12;

/// Login burns a bcrypt verification against it on unknown identifiers so the unknown path pays the
/// same cost — without it, response latency is a user-enumeration oracle.
pub const DUMMY_BCRYPT_HASH: &str = "$2b$12$B2i4fbJ4ISySJJSPyi13iu4.LRUsShzTJ1o/EQfjfk8VAgFYtv99K";

/// TTL of emailed verify-email / reset-password / change-email codes; older rows are invalid at lookup —
/// an emailed link must not stay usable forever.
pub const EMAIL_VERIFICATION_CODE_TTL_SECONDS: u64 = 1800;

/// Bounded so an unreachable directory fails fast instead of hanging the login request
pub const LDAP_CONNECT_TIMEOUT_SECONDS: u64 = 5;
/// Hard wall-clock budget for the whole search-then-bind sequence; exceeding it fails the login as
/// `directory_unavailable` (503) instead of pinning request workers on a slow directory.
pub const LDAP_TIMEOUT_SECONDS: u64 = 10;

pub const DEFAULT_HTTP_CLIENT_TIMEOUT_SECS: u64 = 30;
pub const DEFAULT_HTTP_CLIENT_CONNECT_TIMEOUT_SECS: u64 = 10;

pub const OAUTH_STATE_TTL_SECONDS: u64 = 300;
pub const OAUTH_STATE_VALIDATION_TIMEOUT_SECONDS: i64 = 300;

/// Unauthenticated OAuth endpoints doing upstream I/O (JWKS fetch / code2session) or per-request
/// state writes — uncapped, each request costs an outbound HTTPS call or a Redis write (amplification DoS).
pub const OAUTH_UPSTREAM_LOGIN_IP_RATE_LIMIT: (i64, usize) = (10, 60);
/// Seeds OAuth state + a client_app DB read per request; higher ceiling since legitimate SPAs hit it per login
pub const OAUTH_AUTHORIZE_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// Redis GETDEL plus DB reads per request; same ceiling as /authorize so an unauthenticated code flood can't hammer Redis/DB
pub const OAUTH_TOKEN_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// Stateless pass-through registration (DEC-mcp-server-007) — every valid call returns the same preset
/// client, so the cap only bounds response amplification.
pub const MCP_CLIENT_REGISTRATION_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const DEVICE_AUTHORIZE_IP_RATE_LIMIT: (i64, usize) = (10, 60);

pub const DEFAULT_JWT_EXPIRATION_SECONDS: i64 = 7 * 24 * 60 * 60;

pub const DEVICE_CODE_TTL_SECONDS: u64 = 900;
pub const DEVICE_CODE_DEFAULT_INTERVAL_SECONDS: i64 = 5;
pub const DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS: i64 = 5;
pub const DEVICE_CODE_USER_CODE_LENGTH: usize = 8;
pub const DEVICE_CODE_USER_CODE_ALPHABET: &str = "BCDFGHJKMNPQRSTVWXYZ";

/// id_token lifetime. Short on purpose: only covers the client's post-exchange validation window,
/// bounding replay value without a revocation surface.
pub const OIDC_ID_TOKEN_TTL_SECONDS: i64 = 600;
/// Overlap during which a rotated-away signing key stays in JWKS so pre-rotation tokens remain verifiable
pub const OIDC_SIGNING_KEY_RETENTION_SECONDS: i64 = 7 * 24 * 3600;
pub const OAUTH_DISCOVERY_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const OAUTH_JWKS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const TURNSTILE_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const OAUTH_USERINFO_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// Anonymous pre-auth status GETs (one realm_config read each) share the sibling anonymous public
/// GETs' cap (discovery/JWKS/turnstile-status) — they must not be probed at scale.
pub const EMAIL_OTP_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const PHONE_LOGIN_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const REGISTRATION_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const LDAP_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
pub const PASSKEY_STATUS_IP_RATE_LIMIT: (i64, usize) = (30, 60);
/// Size bound for the optional authorize `scope`/`nonce` params — stored verbatim in Redis OAuth
/// state, so unbounded they are a Redis-storage write primitive.
pub const OAUTH_AUTHORIZE_EXTRA_PARAM_MAX_BYTES: usize = 4096;
/// Cache-Control max-age for public discovery/JWKS. Safe with rotation: a client hitting an unknown
/// `kid` refetches JWKS per standard behavior, so the cached document can't break verification.
pub const OIDC_PUBLIC_CACHE_MAX_AGE_SECONDS: u32 = 300;

/// Byte cap on a CIMD client_id (an https URL) — keeps it out of Redis-key/log-injection territory
/// and bounds the derived metadata URL before validation.
pub const CIMD_CLIENT_ID_MAX_BYTES: usize = 512;
/// One authorize attempt costs at most one outbound fetch; honest clients cache their own metadata,
/// so a small fixed budget bounds the SSRF-hardened outbound surface.
pub const CIMD_FETCH_IP_RATE_LIMIT: (i64, usize) = (10, 60);
/// Bounds aggregate outbound calls when many users of one realm authorize CIMD clients in a burst
pub const CIMD_FETCH_REALM_RATE_LIMIT: (i64, usize) = (30, 60);
/// Total wall-clock budget for one metadata fetch; exceeding it fails client validation, no retries
pub const CIMD_FETCH_TIMEOUT_SECONDS: u64 = 5;
/// Hard size cap on a metadata document response body
pub const CIMD_DOC_MAX_BYTES: usize = 64 * 1024;
/// Max `redirect_uris` entries a metadata document may declare (each must exact-match the callback anyway)
pub const CIMD_REDIRECT_URIS_MAX: usize = 8;
/// Default positive-cache TTL when the document declares no Cache-Control
pub const CIMD_SUCCESS_CACHE_TTL_SECONDS: u64 = 300;
/// Ceiling even when the document asks for longer max-age — stale-client recovery must stay bounded
pub const CIMD_SUCCESS_CACHE_MAX_TTL_SECONDS: u64 = 86_400;
/// Negative-cache TTL after a failed fetch: repeated attempts against a broken CIMD origin must not
/// turn Herald into a fetch amplifier.
pub const CIMD_NEGATIVE_CACHE_TTL_SECONDS: u64 = 60;
/// Byte cap on a whitelist entry's resource URI (RFC 8707 target string)
pub const EXTERNAL_MCP_RESOURCE_URI_MAX_BYTES: usize = 2048;
/// Max scope tokens per whitelist entry
pub const EXTERNAL_MCP_RESOURCE_SCOPE_MAX_COUNT: usize = 32;
/// Byte cap per scope token (RFC 6749 §3.3 charset); bounds storage and JWT size
pub const EXTERNAL_MCP_RESOURCE_SCOPE_TOKEN_MAX_BYTES: usize = 128;

#[cfg(test)]
mod tests {
    use super::*;

    // WHY: P0 acceptance value (DEC-011 anti-abuse economics) with no other executable anchor —
    // silent loosening changes platform abuse posture with no failing test.
    #[test]
    fn signup_ip_quota_is_two_realms_per_24h() {
        assert_eq!(SIGNUP_IP_RATE_LIMIT, (2, 86_400));
    }

    // WHY: bounds outbound mail to unverified addresses on an unauthenticated endpoint that skips
    // Turnstile — silent loosening reopens a mail-bombing vector with no failing test.
    #[test]
    fn signup_code_request_limits_are_one_per_two_minutes() {
        assert_eq!(SIGNUP_CODE_REQUEST_IP_RATE_LIMIT, (1, 120));
        assert_eq!(SIGNUP_CODE_REQUEST_EMAIL_RATE_LIMIT, (1, 120));
    }

    // WHY: the platform's primary online brute-force / mail-bombing bound, tuned against industry
    // anchors — silent loosening reopens that surface with no failing test.
    #[test]
    fn auth_rate_limits_keep_reviewed_thresholds() {
        assert_eq!(LOGIN_IP_RATE_LIMIT, (30, 60));
        assert_eq!(LOGIN_IDENTIFIER_RATE_LIMIT, (5, 60));
        assert_eq!(REGISTER_IP_RATE_LIMIT, (10, 60));
        assert_eq!(OTP_SEND_IP_RATE_LIMIT, (10, 60));
        assert_eq!(PASSKEY_USER_RATE_LIMIT, (5, 60));
    }

    // WHY: every SMS send has direct monetary cost — loosening any of these reopens SMS-bombing /
    // billing exposure with no failing test.
    #[test]
    fn sms_rate_limits_keep_reviewed_thresholds() {
        assert_eq!(SMS_OTP_SEND_IP_RATE_LIMIT, (5, 60));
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

    // WHY: the unified budget only holds while every send path addresses the SAME key — a format
    // change must be conscious, not a silent budget split.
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

    // WHY: protocol-facing security values and the public-endpoint abuse posture — pin them so any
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

    // WHY: the abuse posture of the outbound CIMD fetch surface (SSRF/fetch amplification) and the
    // JWT/state-storage size face — no other executable anchor pins them.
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
