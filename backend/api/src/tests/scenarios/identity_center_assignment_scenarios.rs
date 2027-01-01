// US-ESI-009 场景 1 对应 directory_and_social 的组织 LDAP 登录分支，社交登录无直接对应。
// US-ESI-006 场景 1 仅作权限隔离对照。union_preserves、direct_login、failed_epoch_bumps 测试应用分配而非组织目录。
// weak_reauth、device_confirmation、tenant_boundary、enterprise_issuance、enterprise_mfa、synchronous_revocation 在该故事集无直接对应。

use crate::tests::helpers::{
    auth_helpers::{create_admin_session_with_role, create_admin_session_with_user},
    test_setup_helpers::record_test_user_consent,
};
pub(super) use crate::tests::schema_test_context::SchemaTestContext;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
pub(super) use serde_json::{Value, json};
pub(super) use test_context::test_context;
use tower::ServiceExt;

pub(super) async fn call(
    ctx: &SchemaTestContext,
    token: &str,
    method: &str,
    path: &str,
    data: Value,
    status: u16,
) -> Value {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3");
    if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    let res = ctx
        .create_unified_test_router()
        .oneshot(req.body(Body::from(data.to_string())).unwrap())
        .await
        .unwrap();
    let actual = res.status();
    let location = res
        .headers()
        .get("location")
        .map(|h| h.to_str().unwrap().to_owned());
    let bytes = to_bytes(res.into_body(), 2_000_000).await.unwrap();
    let body = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8(bytes.to_vec()).unwrap()));
    assert_eq!(actual, status, "{method} {path} {body}");
    location.map(Value::String).unwrap_or(body)
}
pub(super) const PORTAL: &str = "/api/user/portal/apps";
pub(super) const ROOT: &str = "/api/identity-center";
pub(super) struct Fixture {
    pub admin: String,
    pub token: String,
    pub uid: String,
    pub app: String,
    pub base: String,
}
impl Fixture {
    pub async fn new(ctx: &SchemaTestContext) -> Self {
        let admin = create_admin_session_with_role(ctx, "owner@example.com", 1800).await;
        let (token, uid) = create_admin_session_with_user(ctx, "employee@example.com", 1800).await;
        record_test_user_consent(&ctx.app_state.pool, uid.parse().unwrap(), &ctx._realm_id).await;
        let item=call(ctx,&admin,"POST","/api/client",json!({"clientId":"managed-app","name":"Payroll","enabled":true,"assignmentRequired":true,"redirectUris":[],"loginUrl":"https://pay.example/login"}),201).await;
        let app = item["id"].as_str().unwrap().to_owned();
        Self {
            admin,
            token,
            uid,
            base: format!("{ROOT}/apps/{app}"),
            app,
        }
    }
    pub async fn assign(&self, ctx: &SchemaTestContext) -> String {
        let body = call(
            ctx,
            &self.admin,
            "POST",
            &format!("{}/assignments", self.base),
            json!({"userIds":[self.uid]}),
            200,
        )
        .await;
        body["directAndGroupAssignments"][0]["assignmentId"]
            .as_str()
            .unwrap()
            .into()
    }
    pub async fn portal(&self, ctx: &SchemaTestContext) -> Value {
        call(ctx, &self.token, "GET", PORTAL, Value::Null, 200).await["apps"].clone()
    }
}
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn union_preserves_access_until_last_source_is_removed(ctx: &mut SchemaTestContext) {
    let f = Fixture::new(ctx).await;
    assert_eq!(f.portal(ctx).await, json!([]));
    let groups = format!("{ROOT}/groups");
    let group = call(ctx, &f.admin, "POST", &groups, json!({"name":"Sales"}), 201).await;
    let gid = group["id"].as_str().unwrap();
    let members = format!("{groups}/{gid}/members");
    let assignments = format!("{}/assignments", f.base);
    let direct = f.assign(ctx).await;
    crate::tests::helpers::rbac_helpers::grant_single_permission(ctx, &f.uid, "users", "manage")
        .await;
    call(
        ctx,
        &f.token,
        "POST",
        &assignments,
        json!({"groupIds":[gid]}),
        403,
    )
    .await;
    for count in [1, 0] {
        let added = call(
            ctx,
            &f.admin,
            "POST",
            &members,
            json!({"userIds":[f.uid]}),
            200,
        )
        .await;
        assert_eq!(added["addedCount"], count);
    }
    let both = call(
        ctx,
        &f.admin,
        "POST",
        &assignments,
        json!({"groupIds":[gid]}),
        200,
    )
    .await;
    let employees = both["effectiveEmployees"].as_array().unwrap();
    assert_eq!(employees.len(), 1);
    assert_eq!(employees[0]["sources"].as_array().unwrap().len(), 2);
    call(
        ctx,
        &f.admin,
        "DELETE",
        &format!("{members}/{}", f.uid),
        Value::Null,
        204,
    )
    .await;
    assert_eq!(f.portal(ctx).await[0]["accessStatus"], "ready");
    call(
        ctx,
        &f.admin,
        "DELETE",
        &format!("{assignments}/{direct}"),
        Value::Null,
        204,
    )
    .await;
    assert_eq!(f.portal(ctx).await, json!([]));
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn weak_reauth_cannot_upgrade_sso_and_revocation_blocks_pending_code(
    ctx: &mut SchemaTestContext,
) {
    use crate::tests::helpers::oauth_pkce_helpers::{
        compute_code_challenge, extract_auth_code_from_redirect, generate_code_verifier,
        generate_state, oauth_authorize, oauth_token_exchange,
    };
    use herald_core::domain::authentication::{ReauthFactor, ReauthResult, TargetOperation};
    let f = Fixture::new(ctx).await;
    let r = &ctx._realm_id;
    let redirect = "https://pay.example/callback";
    let client = "managed-app";
    let verifier = generate_code_verifier();
    let challenge = compute_code_challenge(&verifier);
    let state = generate_state();
    // Empty redirect registration is valid for a SAML-only app but can never act as a wildcard.
    assert!(
        oauth_authorize(ctx, r, client, redirect, &state, &challenge, "S256")
            .await
            .status()
            .is_client_error()
    );
    sqlx::query("UPDATE client_app SET require_mfa=true,redirect_uris=$2 WHERE id=$1::uuid")
        .bind(&f.app)
        .bind(json!([redirect]))
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    assert_eq!(
        oauth_authorize(ctx, r, client, redirect, &state, &challenge, "S256")
            .await
            .status(),
        302
    );
    let url = format!("/api/oauth/{r}/consent");
    let mut request =
        json!({"oauth_client_id":client,"state":state,"redirect_uri":redirect,"approved":true});
    assert_eq!(
        call(ctx, &f.token, "POST", &url, request.clone(), 403).await["code"],
        "EIC_ASSIGNMENT_REQUIRED"
    );
    let assignment = f.assign(ctx).await;
    unsafe {
        std::env::set_var("RP_ID", "localhost");
        std::env::set_var("RP_ORIGIN", "https://localhost");
    }
    crate::tests::helpers::passkey_flow_helpers::setup_realm_passkey_config(ctx, r, true).await;
    sqlx::query("INSERT INTO user_passkey_credential(user_id,realm_id,rp_id,credential_id,credential_public_key) VALUES($1::uuid,$2,'other.example','id','key')").bind(&f.uid).bind(r).execute(&ctx.app_state.pool).await.unwrap();
    let probe = format!("{url}?oauth_client_id={client}&redirect_uri={redirect}&state={state}");
    let factors = call(ctx, &f.token, "GET", &probe, Value::Null, 200).await;
    assert_eq!(factors["mfaEnrollmentRequired"], true);
    assert_eq!(factors["allowedReauthFactors"], json!([]));
    assert_eq!(
        call(ctx, &f.token, "POST", &url, request.clone(), 403).await["code"],
        "EIC_MFA_ENROLLMENT_REQUIRED"
    );
    sqlx::query("UPDATE user_passkey_credential SET rp_id='localhost' WHERE user_id=$1::uuid")
        .bind(&f.uid)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    assert_eq!(
        call(ctx, &f.token, "GET", &probe, Value::Null, 200).await["allowedReauthFactors"],
        json!(["passkey"])
    );
    sqlx::query("INSERT INTO user_totp_config(id,user_id,realm_id,secret_hash,enabled,created_at,updated_at) VALUES(uuidv7(),$1::uuid,$2,'fixture',true,now(),now())").bind(&f.uid).bind(r).execute(&ctx.app_state.pool).await.unwrap();
    let issue = |factor| {
        ctx.app_state.reauth_store.issue(ReauthResult {
            factor,
            verified_at: chrono::Utc::now(),
            realm_id: r.clone(),
            client_app_id: ctx._client_app_id.parse().unwrap(),
            user_id: f.uid.clone(),
            target_operation: TargetOperation::SsoReauth,
            expires_at: chrono::Utc::now() + chrono::Duration::minutes(2),
            consumed: false,
        })
    };
    request["reauthToken"] = issue(ReauthFactor::Password).await.unwrap().into();
    assert_eq!(
        call(ctx, &f.token, "POST", &url, request.clone(), 403).await["code"],
        "EIC_MFA_STEP_UP_REQUIRED"
    );
    assert_eq!(
        call(ctx, &f.token, "GET", PORTAL, Value::Null, 200).await["sessionMfaVerified"],
        false
    );
    request["reauthToken"] = issue(ReauthFactor::Totp).await.unwrap().into();
    let result = call(ctx, &f.token, "POST", &url, request, 200).await;
    assert_eq!(result["status"], "authorized");
    assert_eq!(
        call(ctx, &f.token, "GET", PORTAL, Value::Null, 200).await["sessionMfaVerified"],
        true
    );
    use herald_core::domain::authentication::BrowserTokenService;
    let mut code =
        extract_auth_code_from_redirect(result["redirect_to"].as_str().unwrap()).unwrap();
    let old = chrono::Utc::now() - chrono::Duration::hours(1);
    for fresh in [true, false] {
        let exchange = oauth_token_exchange(
            ctx,
            r,
            "authorization_code",
            &code,
            redirect,
            client,
            &verifier,
        )
        .await;
        assert_eq!(exchange.status(), 200);
        let body: Value = crate::tests::response_json(exchange).await;
        let tokens = &ctx.app_state.browser_token_service;
        let data = tokens
            .lookup_access_token(body["access_token"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        let family = tokens
            .family_auth_state(data.family_id)
            .await
            .unwrap()
            .unwrap();
        assert!(family.mfa_verified);
        let at = family.auth_ceremony_at.unwrap();
        if fresh {
            assert!(at > old);
            let source = tokens.lookup_access_token(&f.token).await.unwrap().unwrap();
            tokens
                .mark_family_mfa_verified(source.family_id, Some(old))
                .await
                .unwrap();
        } else {
            assert_eq!(
                at.timestamp(),
                old.timestamp(),
                "inherited MFA cannot satisfy a new ForceAuthn"
            );
        }
        let next = generate_state();
        assert_eq!(
            oauth_authorize(ctx, r, client, redirect, &next, &challenge, "S256")
                .await
                .status(),
            302
        );
        let consent = call(
            ctx,
            &f.token,
            "POST",
            &url,
            json!({"oauth_client_id":client,"state":next,"redirect_uri":redirect,"approved":true}),
            200,
        )
        .await;
        code = extract_auth_code_from_redirect(consent["redirect_to"].as_str().unwrap()).unwrap();
    }
    call(
        ctx,
        &f.admin,
        "DELETE",
        &format!("{}/assignments/{assignment}", f.base),
        Value::Null,
        204,
    )
    .await;
    assert_eq!(
        oauth_token_exchange(
            ctx,
            r,
            "authorization_code",
            &code,
            redirect,
            client,
            &verifier
        )
        .await
        .status(),
        403
    );
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn direct_login_and_refresh_obey_current_policy_without_revoking_the_portal(
    ctx: &mut SchemaTestContext,
) {
    use crate::tests::helpers::test_setup_helpers::create_test_user;
    use herald_core::domain::authentication::BrowserTokenService;
    create_test_user(ctx, "employee@example.com", "StrongPassword1!").await;
    let f = Fixture::new(ctx).await;
    let login = format!("/api/auth/{}/login", ctx._realm_id);
    let payload = json!({"email":"employee@example.com","password":"StrongPassword1!","clientId":"managed-app","turnstileToken":"dummy"});
    assert_eq!(
        call(ctx, "", "POST", &login, payload.clone(), 403).await["code"],
        "EIC_ASSIGNMENT_REQUIRED"
    );
    let assignment = f.assign(ctx).await;
    let tokens = call(ctx, "", "POST", &login, payload.clone(), 200).await;
    let access = tokens["accessToken"].as_str().unwrap();
    let service = &ctx.app_state.browser_token_service;
    assert!(service.lookup_access_token(access).await.unwrap().is_some());
    call(
        ctx,
        &f.admin,
        "DELETE",
        &format!("{}/assignments/{assignment}", f.base),
        Value::Null,
        204,
    )
    .await;
    assert!(service.lookup_access_token(access).await.unwrap().is_none());
    let refresh = "/api/auth/browser-token/refresh";
    call(
        ctx,
        "",
        "POST",
        refresh,
        json!({"refreshToken":tokens["refreshToken"]}),
        401,
    )
    .await;
    f.assign(ctx).await;
    let weak = call(ctx, "", "POST", &login, payload.clone(), 200).await;
    sqlx::query("UPDATE client_app SET require_mfa=true WHERE id=$1::uuid")
        .bind(&f.app)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    call(
        ctx,
        "",
        "POST",
        refresh,
        json!({"refreshToken":weak["refreshToken"]}),
        401,
    )
    .await;
    assert_eq!(
        call(ctx, "", "POST", &login, payload, 403).await["code"],
        "EIC_MFA_ENROLLMENT_REQUIRED"
    );
    assert_eq!(f.portal(ctx).await[0]["requireMfa"], true);
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn device_confirmation_can_retry_step_up_and_reuse_strong_session(
    ctx: &mut SchemaTestContext,
) {
    use crate::tests::{
        helpers::device_code_helpers::{device_authorize, device_token_poll, device_verify},
        response_json,
    };
    use herald_core::domain::authentication::{ReauthFactor, ReauthResult, TargetOperation};
    let f = Fixture::new(ctx).await;
    f.assign(ctx).await;
    let r = &ctx._realm_id;
    sqlx::query(
        "UPDATE client_app SET device_code_grant_enabled=true,require_mfa=true WHERE id=$1::uuid",
    )
    .bind(&f.app)
    .execute(&ctx.app_state.pool)
    .await
    .unwrap();
    unsafe {
        std::env::set_var("RP_ID", "localhost");
        std::env::set_var("RP_ORIGIN", "https://localhost");
    }
    crate::tests::helpers::passkey_flow_helpers::setup_realm_passkey_config(ctx, r, true).await;
    sqlx::query("UPDATE client_app SET allowed_origins=$2 WHERE id=$1::uuid")
        .bind(&ctx._client_app_id)
        .bind(json!(["https://portal.example"]))
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO user_passkey_credential(user_id,realm_id,rp_id,credential_id,credential_public_key) VALUES($1::uuid,$2,'portal.example','id','key')").bind(&f.uid).bind(r).execute(&ctx.app_state.pool).await.unwrap();
    let path = format!("/api/device/{r}/confirm");
    for first in [true, false] {
        let auth: Value = response_json(device_authorize(ctx, r, "managed-app").await).await;
        assert_eq!(
            device_verify(ctx, r, auth["user_code"].as_str().unwrap(), &f.token)
                .await
                .status(),
            200
        );
        let mut body = json!({"user_code":auth["user_code"],"approved":true});
        if first {
            assert_eq!(
                call(ctx, &f.token, "POST", &path, body.clone(), 403).await["code"],
                "EIC_MFA_ENROLLMENT_REQUIRED"
            );
            let req = Request::post(&path)
                .header("authorization", format!("Bearer {}", f.token))
                .header("origin", "https://portal.example")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            let response = ctx.create_unified_test_router().oneshot(req).await.unwrap();
            assert_eq!(response.status(), 403);
            let error: Value = response_json(response).await;
            assert_eq!(error["code"], "EIC_MFA_STEP_UP_REQUIRED");
            body["reauthToken"] = ctx
                .app_state
                .reauth_store
                .issue(ReauthResult {
                    factor: ReauthFactor::Passkey,
                    verified_at: chrono::Utc::now(),
                    realm_id: r.clone(),
                    client_app_id: ctx._client_app_id.parse().unwrap(),
                    user_id: f.uid.clone(),
                    target_operation: TargetOperation::SsoReauth,
                    expires_at: chrono::Utc::now() + chrono::Duration::minutes(2),
                    consumed: false,
                })
                .await
                .unwrap()
                .into();
        }
        call(ctx, &f.token, "POST", &path, body, 200).await;
        assert_eq!(
            device_token_poll(ctx, r, auth["device_code"].as_str().unwrap())
                .await
                .status(),
            200
        );
    }
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn directory_and_social_first_factors_cannot_bypass_managed_app_policy(
    ctx: &mut SchemaTestContext,
) {
    use super::{
        org_ldap_scenarios::{router_with_org_ldap, seed_org_with_ldap},
        user_passkey_scenarios::{create_session, setup_realm_totp_config},
    };
    use crate::tests::{
        helpers::{
            auth_helpers::enable_totp_for_session,
            ldap_helpers::{MockLdapAuthenticator, MockLdapState, MockLdapUser},
            oauth_pkce_helpers::{
                compute_code_challenge, generate_code_verifier, generate_state, oauth_authorize,
            },
            test_setup_helpers::create_test_user,
        },
        response_json,
    };
    use herald_api_oauth::callback::{DownstreamAuthOutcome, issue_downstream_authorization};
    use herald_core::domain::{
        authentication::BrowserTokenService, enterprise_identity::EnterpriseProtocol,
    };
    let client = "directory-app";
    let (app, org) = seed_org_with_ldap(ctx, client).await;
    let email = "bob@acme.example";
    let uid = create_test_user(ctx, email, "ignored-pw").await;
    let r = &ctx._realm_id;
    let dn = "uid=bob,dc=acme,dc=example";
    ctx.app_state
        .enterprise_identity_repo
        .create_identity_link(
            r,
            app,
            org,
            EnterpriseProtocol::Ldap,
            dn,
            uid,
            Some(email),
            Some("Bob"),
        )
        .await
        .unwrap();
    let ldap = MockLdapAuthenticator::new(MockLdapState {
        users: vec![MockLdapUser {
            username: "bob".into(),
            password: "corp-password".into(),
            dn: dn.into(),
            email: Some(email.into()),
            display_name: Some("Bob".into()),
        }],
        fail_with: None,
    });
    let (router, state) = router_with_org_ldap(ctx, std::sync::Arc::new(ldap));
    let login = || {
        router.clone().oneshot(
            Request::post(format!("/api/auth/org-ldap/{r}/{org}/login"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"clientId":client,"username":"bob","password":"corp-password"})
                        .to_string(),
                ))
                .unwrap(),
        )
    };
    let nonce = generate_state();
    let challenge = compute_code_challenge(&generate_code_verifier());
    let headers = axum::http::HeaderMap::new();
    let social = || {
        issue_downstream_authorization(
            &state, r, uid, &nonce, client, "google", &headers, None, None,
        )
    };
    sqlx::query("UPDATE client_app SET assignment_required=true,require_mfa=true WHERE id=$1")
        .bind(app)
        .execute(&state.pool)
        .await
        .unwrap();
    assert_eq!(login().await.unwrap().status(), 403);
    assert!(matches!(social().await,Err(e) if e.status()==403));
    sqlx::query("INSERT INTO eic_app_assignments(realm_id,client_app_id,principal_type,user_id) VALUES($1,$2,'user',$3)").bind(r).bind(app).bind(uid).execute(&state.pool).await.unwrap();
    assert_eq!(login().await.unwrap().status(), 403);
    assert!(matches!(social().await,Err(e) if e.status()==403));
    setup_realm_totp_config(ctx, true, false).await;
    crate::tests::helpers::realm_totp_dek_helpers::set_test_totp_kek_material();
    let session = create_session(ctx, email, "ignored-pw").await;
    let (_, codes) = enable_totp_for_session(ctx, &session, "ignored-pw").await;
    let pending: Value = response_json(login().await.unwrap()).await;
    assert!(pending["accessToken"].is_null());
    let verify = format!("/api/auth/{r}/login/verify-totp");
    let req = Request::post(&verify)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"tempToken":pending["challengeToken"],"backupCode":codes[0]}).to_string(),
        ))
        .unwrap();
    let verified: Value = response_json(router.oneshot(req).await.unwrap()).await;
    let access = verified["accessToken"]
        .as_str()
        .expect("directory token after MFA");
    assert!(
        state
            .browser_token_service
            .lookup_access_token(access)
            .await
            .unwrap()
            .unwrap()
            .mfa_verified
    );
    assert_eq!(
        oauth_authorize(
            ctx,
            r,
            client,
            "http://localhost:5173/cb",
            &nonce,
            &challenge,
            "S256"
        )
        .await
        .status(),
        302
    );
    let Ok(DownstreamAuthOutcome::SecondFactorRequired(step)) = social().await else {
        panic!("social callback must challenge before issuing")
    };
    let result = call(
        ctx,
        "",
        "POST",
        &verify,
        json!({"tempToken":step.temp_token,"backupCode":codes[1]}),
        200,
    )
    .await;
    assert!(
        result["redirectTo"].is_string() || result["accessToken"].is_string(),
        "{result}"
    );
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn tenant_boundary_builtin_protection_and_scim_prerequisites(ctx: &mut SchemaTestContext) {
    let f = Fixture::new(ctx).await;
    let pool = &ctx.app_state.pool;
    sqlx::query("INSERT INTO realm(id,name) VALUES('foreign','Other')")
        .execute(pool)
        .await
        .unwrap();
    let group: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO eic_employee_groups(realm_id,name) VALUES('foreign','Sales') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let app:uuid::Uuid=sqlx::query_scalar("INSERT INTO client_app(realm_id,client_id,name,enabled,is_first_party,allowed_origins,redirect_uris) VALUES('foreign','managed-app','Sales',true,false,'[]','[]') RETURNING id").fetch_one(pool).await.unwrap();
    for path in [
        format!("{ROOT}/groups/{group}"),
        format!("{ROOT}/apps/{app}/assignments"),
    ] {
        call(ctx, &f.admin, "GET", &path, Value::Null, 404).await;
    }
    call(
        ctx,
        &f.admin,
        "POST",
        &format!("{}/assignments", f.base),
        json!({"groupIds":[group]}),
        404,
    )
    .await;
    call(
        ctx,
        &f.admin,
        "POST",
        &format!("{ROOT}/apps/{app}/assignments"),
        json!({"userIds":[f.uid]}),
        404,
    )
    .await;
    assert_eq!(
        call(
            ctx,
            &f.admin,
            "POST",
            &format!("{ROOT}/apps/{}/assignments", ctx._client_app_id),
            json!({"userIds":[f.uid]}),
            400
        )
        .await["code"],
        "EIC_BUILTIN_CLIENT_IMMUTABLE"
    );
    let client = format!("/api/client/{}", f.app);
    let scim = format!("{}/scim-outbound", f.base);
    let config =
        json!({"baseUrl":"https://scim.example","enabled":true,"bearerToken":"test-token"});
    call(
        ctx,
        &f.admin,
        "PUT",
        &client,
        json!({"assignmentRequired":false}),
        200,
    )
    .await;
    call(ctx, &f.admin, "PUT", &scim, config.clone(), 400).await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &client,
        json!({"assignmentRequired":true}),
        200,
    )
    .await;
    call(ctx, &f.admin, "PUT", &scim, config, 200).await;
    call(
        ctx,
        &f.admin,
        "PUT",
        &client,
        json!({"assignmentRequired":false}),
        400,
    )
    .await;
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn failed_epoch_bumps_keep_removal_retryable_and_disable_unconfirmed(
    ctx: &mut SchemaTestContext,
) {
    let f = Fixture::new(ctx).await;
    let assignment = format!("{}/assignments/{}", f.base, f.assign(ctx).await);
    let cache = &ctx.app_state.cache;
    let redis = cache.redis_manager().is_some();
    if redis {
        let pair = format!("bt:uc_epoch:{}:{}", f.uid, f.app);
        cache.set_ex(&pair, "invalid", 60).await.unwrap();
        call(ctx, &f.admin, "DELETE", &assignment, Value::Null, 503).await;
        cache.del(&pair).await.unwrap();
        assert_eq!(f.portal(ctx).await, json!([]));
        let state = &ctx.app_state;
        assert_eq!(
            sqlx::query("UPDATE eic_session_revocations SET next_run_at=now()")
                .execute(&state.pool)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
        herald_worker::ScimOutboundJob::new(
            state.pool.clone(),
            state.jwt_secret.clone(),
            state.outbound_scim_config.clone(),
            state.browser_token_service.clone(),
        )
        .retry_revocations()
        .await
        .unwrap();
        assert_eq!(cache.get(&pair).await.unwrap().as_deref(), Some("1"));
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM eic_session_revocations")
                .fetch_one(&state.pool)
                .await
                .unwrap(),
            0
        );
    } else {
        call(ctx, &f.admin, "DELETE", &assignment, Value::Null, 204).await;
    }
    let epoch = format!("bt:user_epoch:{}", f.uid);

    for (status, confirmed) in [(500, false), (200, true)] {
        if !confirmed && !redis {
            sqlx::query("UPDATE account SET status=2 WHERE id=$1::uuid")
                .bind(&f.uid)
                .execute(&ctx.app_state.pool)
                .await
                .unwrap();
        } else {
            if !confirmed {
                cache.set_ex(&epoch, "invalid", 60).await.unwrap();
            }
            call(
                ctx,
                &f.admin,
                "PUT",
                &format!("/api/users/{}", f.uid),
                json!({"status":"forbidden"}),
                status,
            )
            .await;
        }
        let summary = call(
            ctx,
            &f.admin,
            "GET",
            &format!("{ROOT}/users/{}/offboarding-summary", f.uid),
            Value::Null,
            200,
        )
        .await;
        assert_eq!(summary["heraldSessionsRevoked"], confirmed);
        if !confirmed {
            cache.del(&epoch).await.unwrap();
        }
    }
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn enterprise_issuance_waits_for_removal_before_reading_access(ctx: &mut SchemaTestContext) {
    use herald_core::domain::enterprise_identity::EnterpriseProtocol;
    let f = Fixture::new(ctx).await;
    f.assign(ctx).await;
    let mut tx = ctx.app_state.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM client_app WHERE id=$1::uuid FOR UPDATE")
        .bind(&f.app)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("DELETE FROM eic_app_assignments WHERE client_app_id=$1::uuid")
        .bind(&f.app)
        .execute(&mut *tx)
        .await
        .unwrap();
    let issue = herald_api_auth::enterprise_pending::issue_enterprise_browser_token(
        &ctx.app_state,
        &ctx._realm_id,
        f.uid.parse().unwrap(),
        Some("managed-app"),
        EnterpriseProtocol::Ldap,
        false,
    );
    tokio::pin!(issue);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(300), &mut issue)
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    assert!(issue.await.is_err());
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn enterprise_mfa_denial_needs_only_one_connection(ctx: &mut SchemaTestContext) {
    use herald_core::domain::enterprise_identity::EnterpriseProtocol;
    let f = Fixture::new(ctx).await;
    f.assign(ctx).await;
    let mut state = (*ctx.app_state).clone();
    state.pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*state.pool.connect_options()).clone())
        .await
        .unwrap();
    sqlx::query("UPDATE client_app SET require_mfa=true WHERE id=$1::uuid")
        .bind(&f.app)
        .execute(&state.pool)
        .await
        .unwrap();
    let issue = herald_api_auth::enterprise_pending::issue_enterprise_browser_token(
        &state,
        &ctx._realm_id,
        f.uid.parse().unwrap(),
        Some("managed-app"),
        EnterpriseProtocol::Ldap,
        false,
    );
    let error = tokio::time::timeout(std::time::Duration::from_secs(3), issue)
        .await
        .unwrap()
        .err()
        .unwrap();
    assert_eq!(error.status(), 403);
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn synchronous_revocation_cannot_skip_a_worker_claim(ctx: &mut SchemaTestContext) {
    use herald_core::infrastructure::identity_center::revoke_pending_sessions;
    let state = &ctx.app_state;
    let batch:uuid::Uuid=sqlx::query_scalar("INSERT INTO eic_session_revocations(batch_id,user_id,client_app_id) VALUES(uuidv7(),uuidv7(),uuidv7()) RETURNING batch_id").fetch_one(&state.pool).await.unwrap();
    let mut worker = state.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM eic_session_revocations FOR UPDATE")
        .execute(&mut *worker)
        .await
        .unwrap();
    let revoke = revoke_pending_sessions(&state.pool, &*state.browser_token_service, Some(batch));
    tokio::pin!(revoke);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(300), &mut revoke)
            .await
            .is_err()
    );
    worker.rollback().await.unwrap();
    revoke.await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM eic_session_revocations")
            .fetch_one(&state.pool)
            .await
            .unwrap(),
        0
    );
}
