// OIDC attribute-claim scenario tests (US-UA-004): third-party-visible
// attributes with values enter BOTH the id_token and userinfo as flat
// claims (single value → string, multi value → array, same values in both
// surfaces); not-third-party-visible attributes never appear in either;
// realms without visible values keep token/userinfo output identical to
// the pre-attribute state.
//
// User Story: US-UA-004 (third-party apps read visible attributes from the
// login credential).
//
// WHY these tests exist: the passive-exposure face is the ONLY thing the
// thirdPartyVisible switch gates (DEC-user-attributes-006) — a leak of a
// non-visible attribute into a token is a security-boundary defect (PRD
// §4.2), and a drift between id_token and userinfo breaks the
// same-source-same-value promise of the OIDC PRD.

use crate::tests::helpers::auth_helpers::create_admin_session_with_role;
use crate::tests::helpers::oauth_pkce_helpers::{
    compute_code_challenge, create_client_app_with_redirect_uris, extract_auth_code_from_redirect,
    generate_code_verifier, generate_state, login_with_oauth, oauth_authorize_with_oidc,
    oauth_token_exchange,
};
use crate::tests::helpers::test_setup_helpers::create_test_user;
use crate::tests::helpers::user_attribute_helpers::{
    declare_user_attribute, response_json, seed_user_attribute_value,
};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::Value;
use test_context::test_context;
use tower::ServiceExt;

async fn ensure_signing_key(ctx: &TestContext) {
    ctx.app_state
        .oidc_signing_key_store
        .ensure_active_key()
        .await
        .expect("Failed to bootstrap OIDC signing key for test schema");
}

/// Full login → authorization code exchange for an openid flow; returns
/// (id_token, access_token).
async fn oidc_login_exchange(
    ctx: &mut TestContext,
    realm_id: &str,
    client_id: &str,
    redirect_uri: &str,
    email: &str,
    password: &str,
) -> (String, String) {
    let code_verifier = generate_code_verifier();
    let state = generate_state();
    let code_challenge = compute_code_challenge(&code_verifier);
    let authorize_response = oauth_authorize_with_oidc(
        ctx,
        realm_id,
        client_id,
        redirect_uri,
        &state,
        &code_challenge,
        "S256",
        Some("openid"),
        None,
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);
    let login_response = login_with_oauth(
        ctx,
        realm_id,
        email,
        password,
        client_id,
        redirect_uri,
        &state,
    )
    .await;
    assert_eq!(login_response.status(), StatusCode::OK);
    let login_json = response_json(login_response).await;
    let redirect_to = login_json["redirectTo"].as_str().expect("redirectTo");
    let code = extract_auth_code_from_redirect(redirect_to).expect("auth code");

    ensure_signing_key(ctx).await;
    let response = oauth_token_exchange(
        ctx,
        realm_id,
        "authorization_code",
        &code,
        redirect_uri,
        client_id,
        &code_verifier,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let tokens = response_json(response).await;
    (
        tokens["id_token"].as_str().expect("id_token").to_string(),
        tokens["access_token"]
            .as_str()
            .expect("access_token")
            .to_string(),
    )
}

/// Decode a JWT's payload without verifying (the signature is verified by
/// the oidc_scenarios suite; here we assert claim presence/values).
fn jwt_payload(id_token: &str) -> Value {
    use base64::Engine;
    let payload_b64 = id_token.split('.').nth(1).expect("payload segment");
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .expect("base64 payload");
    serde_json::from_slice(&payload).expect("payload JSON")
}

async fn userinfo_get(ctx: &TestContext, realm_id: &str, access_token: &str) -> Value {
    let uri = format!("/api/oauth/{}/userinfo", realm_id);
    let response = ctx
        .create_unified_test_router()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {}", access_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response_json(response).await
}

async fn userinfo_post(ctx: &TestContext, realm_id: &str, access_token: &str) -> Value {
    let uri = format!("/api/oauth/{}/userinfo", realm_id);
    let response = ctx
        .create_unified_test_router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {}", access_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response_json(response).await
}

// User Story: US-UA-004 场景 1 + 场景 2
// Covers: visible attributes (single AND multi values) appear in id_token
// AND userinfo with the same values; NOT-visible attributes appear in
// neither (GET and POST userinfo both asserted).
//
// WHY: the negative case is the security boundary (visibility leak =
// defect per PRD §4.2); the positive case with the same values in both
// surfaces pins the shared-read (no drift) design.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_oidc_claims_opt_in_visible_and_negative(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = create_admin_session_with_role(ctx, "ua-oidc-admin@test.com", 1800).await;

    let redirect_uri = "https://ua-oidc-app.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "ua-oidc-app",
        "UA OIDC App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let email = "ua-oidc-user@test.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;

    // One visible single-value, one visible multi-value, one NOT visible.
    declare_user_attribute(
        ctx,
        "plan",
        "Plan",
        "string",
        false,
        None,
        Some(vec!["free".into(), "pro".into()]),
        None,
        false,
        false,
        true,
    )
    .await;
    declare_user_attribute(
        ctx, "tags", "Tags", "string", false, None, None, None, true, false, true,
    )
    .await;
    declare_user_attribute(
        ctx,
        "internal_note",
        "Internal",
        "string",
        false,
        None,
        None,
        None,
        false,
        false,
        false,
    )
    .await;
    seed_user_attribute_value(ctx, user_id, "plan", &["pro"]).await;
    seed_user_attribute_value(ctx, user_id, "tags", &["vip", "beta"]).await;
    seed_user_attribute_value(ctx, user_id, "internal_note", &["secret"]).await;

    let (id_token, access_token) =
        oidc_login_exchange(ctx, &realm_id, "ua-oidc-app", redirect_uri, email, password).await;

    // id_token: visible claims present with the exact shapes.
    let claims = jwt_payload(&id_token);
    assert_eq!(claims["plan"].as_str(), Some("pro"), "claims: {claims}");
    let tags = claims["tags"]
        .as_array()
        .expect("multi value claim is an array");
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0], "vip");
    assert_eq!(tags[1], "beta");

    // userinfo (GET and POST): same claims, same values.
    for label in ["GET", "POST"] {
        let userinfo = if label == "GET" {
            userinfo_get(ctx, &realm_id, &access_token).await
        } else {
            userinfo_post(ctx, &realm_id, &access_token).await
        };
        assert_eq!(
            userinfo["plan"].as_str(),
            Some("pro"),
            "{label}: {userinfo}"
        );
        let tags = userinfo["tags"].as_array().expect("multi claim array");
        assert_eq!(
            (tags.len(), tags[0].as_str(), tags[1].as_str()),
            (2, Some("vip"), Some("beta"))
        );
    }

    // Negative: the NOT-visible attribute never appears anywhere.
    assert!(claims.get("internal_note").is_none(), "claims: {claims}");
    let userinfo = userinfo_get(ctx, &realm_id, &access_token).await;
    assert!(
        userinfo.get("internal_note").is_none(),
        "userinfo: {userinfo}"
    );

    // A visible attribute with NO value contributes no claim.
    declare_user_attribute(
        ctx,
        "visible_unset",
        "Visible Unset",
        "string",
        false,
        None,
        None,
        None,
        false,
        false,
        true,
    )
    .await;
    let (id_token2, _) =
        oidc_login_exchange(ctx, &realm_id, "ua-oidc-app", redirect_uri, email, password).await;
    let claims2 = jwt_payload(&id_token2);
    assert!(claims2.get("visible_unset").is_none());
    assert_eq!(claims2["plan"].as_str(), Some("pro"));
}

// User Story: US-UA-004 (回归：无声明 Realm 与现状一致)
// Covers: a realm without any visible attribute values issues an id_token
// whose claim set is exactly the fixed pre-attribute set — no attribute
// keys, no structural change.
//
// WHY: the compatibility promise is byte-level for empty mappings — a
// stray attribute-shaped key or a changed serialization would break
// existing OIDC clients for every realm that has not adopted attributes.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_oidc_no_visible_attributes_unchanged_claims(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = create_admin_session_with_role(ctx, "ua-oidc-plain@test.com", 1800).await;

    let redirect_uri = "https://ua-plain-app.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "ua-plain-app",
        "UA Plain App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let email = "ua-plain-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    // Declarations exist but none is third-party-visible with a value.
    declare_user_attribute(
        ctx, "hidden", "Hidden", "string", false, None, None, None, false, false, false,
    )
    .await;
    declare_user_attribute(
        ctx,
        "visible_empty",
        "Visible Empty",
        "string",
        false,
        None,
        None,
        None,
        false,
        false,
        true,
    )
    .await;

    let (id_token, access_token) = oidc_login_exchange(
        ctx,
        &realm_id,
        "ua-plain-app",
        redirect_uri,
        email,
        password,
    )
    .await;
    let claims = jwt_payload(&id_token);
    let keys: Vec<&str> = claims
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for key in &keys {
        assert!(
            matches!(
                *key,
                "iss" | "sub" | "aud" | "exp" | "iat" | "email" | "email_verified" | "nickname"
            ),
            "no attribute claims may appear without visible values: {claims}"
        );
    }
    let userinfo = userinfo_get(ctx, &realm_id, &access_token).await;
    let ui_keys: Vec<&str> = userinfo
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert!(
        ui_keys
            .iter()
            .all(|k| matches!(*k, "sub" | "email" | "email_verified" | "nickname")),
        "userinfo stays the fixed claim set: {userinfo}"
    );
}
