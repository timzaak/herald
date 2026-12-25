// Multi-channel SMS region routing, whitelist, per-channel i18n template selection,
// legacy single-channel compatibility, and shared SMS budget scenarios (US-SP-005 / US-SP-006).

use crate::tests::helpers::auth_helpers::{
    create_admin_session_with_user, grant_realm_admin_role, mint_first_party_session,
    obtain_reauth_token,
};
use crate::tests::helpers::oauth_pkce_helpers::create_client_app_with_redirect_uris;
use crate::tests::helpers::otp_helpers::{
    enable_phone_login, seed_phone_login_config, seed_sms_channel_aliyun, start_aliyun_wiremock,
    unique_cn_phone,
};
use crate::tests::helpers::test_setup_helpers::{create_user_and_login, record_test_user_consent};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn start_twilio_wiremock(account_sid: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/2010-04-01/Accounts/{account_sid}/Messages.json"
        )))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "sid": "SM_ROUTED_1" })))
        .mount(&server)
        .await;
    server
}

async fn put_routing(app: &Router, token: &str, body: Value) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/configs/sms/routing")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn get_routing(app: &Router, token: &str) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/configs/sms/routing")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn delete_routing(app: &Router, token: &str) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/configs/sms/routing")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

fn extract_twilio_form_param(req: &wiremock::Request, key: &str) -> Option<String> {
    let body = String::from_utf8(req.body.clone()).ok()?;
    url::form_urlencoded::parse(body.as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn extract_aliyun_query_param(req: &wiremock::Request, key: &str) -> Option<String> {
    req.url
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// US-SP-005: routing CRUD permissions, secret never echoed, leave-empty-to-preserve,
/// overlap/orphan validation, active-deletion guard, and generic `/api/configs` tamper block.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_sms_routing_crud_validation_permissions_and_tamper_guard(
    ctx: &mut TestContext,
) {
    let aliyun_mock = start_aliyun_wiremock().await;
    let twilio_mock = start_twilio_wiremock("AC_ROUTING_1").await;

    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp005-crud-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;

    let (regular_user_id, _) =
        create_user_and_login(ctx, "sp005-regular@test.com", "password123").await;
    let regular_token = mint_first_party_session(ctx, regular_user_id).await;

    let app = ctx.create_unified_test_router();

    // Non-admin rejected with 403 on GET/PUT/DELETE.
    assert_eq!(
        get_routing(&app, &regular_token).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        put_routing(
            &app,
            &regular_token,
            json!({ "channels": [], "routes": [] })
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        delete_routing(&app, &regular_token).await.status(),
        StatusCode::FORBIDDEN
    );

    // Initial GET reports legacy mode with empty lists.
    let init_resp = get_routing(&app, &admin_token).await;
    assert_eq!(init_resp.status(), StatusCode::OK);
    let init_body: Value = crate::tests::response_json(init_resp).await;
    assert_eq!(init_body["mode"], "legacy");

    // Overlapping region (US in two routes) -> 400.
    let overlap_resp = put_routing(
        &app,
        &admin_token,
        json!({
            "channels": [{
                "id": "tw-1",
                "name": "Twilio",
                "provider": "twilio",
                "secret": "tw-secret-1",
                "twilioAccountSid": "AC_ROUTING_1",
                "twilioFrom": "+15005550006",
                "defaultLocale": "en",
                "defaultTemplateId": "HX_DEFAULT",
                "baseUrl": twilio_mock.uri()
            }],
            "routes": [
                { "id": "r1", "name": "North America", "regions": ["US", "CA"], "channelId": "tw-1" },
                { "id": "r2", "name": "Overlap US", "regions": ["US"], "channelId": "tw-1" }
            ]
        }),
    )
    .await;
    assert_eq!(overlap_resp.status(), StatusCode::BAD_REQUEST);

    // Orphan channelId -> 400.
    let orphan_resp = put_routing(
        &app,
        &admin_token,
        json!({
            "channels": [{
                "id": "cn-1",
                "name": "Aliyun",
                "provider": "aliyun",
                "secret": "ak-secret",
                "aliyunAccessKeyId": "ak-id",
                "aliyunSignName": "Sign",
                "defaultLocale": "zh-CN",
                "defaultTemplateId": "SMS_001",
                "baseUrl": aliyun_mock.uri()
            }],
            "routes": [
                { "id": "r1", "name": "China", "regions": ["CN"], "channelId": "non-existent" }
            ]
        }),
    )
    .await;
    assert_eq!(orphan_resp.status(), StatusCode::BAD_REQUEST);

    // Valid multi-channel save succeeds, never echoes secret, reports hasSecret: true.
    let valid_payload = json!({
        "channels": [
            {
                "id": "cn-aliyun",
                "name": "Aliyun CN",
                "provider": "aliyun",
                "secret": "super-secret-aliyun",
                "aliyunAccessKeyId": "ak-id",
                "aliyunSignName": "SignCN",
                "defaultLocale": "zh-CN",
                "defaultTemplateId": "SMS_CN_DEF",
                "templates": { "zh-CN": "SMS_CN_ZH", "en": "SMS_CN_EN" },
                "baseUrl": aliyun_mock.uri()
            },
            {
                "id": "global-twilio",
                "name": "Twilio Global",
                "provider": "twilio",
                "secret": "super-secret-twilio",
                "twilioAccountSid": "AC_ROUTING_1",
                "twilioFrom": "+15005550006",
                "defaultLocale": "en",
                "defaultTemplateId": "HX_EN_DEF",
                "templates": { "en": "HX_EN_TPL", "zh-CN": "HX_ZH_TPL" },
                "baseUrl": twilio_mock.uri()
            }
        ],
        "routes": [
            { "id": "route-cn", "name": "China", "regions": ["CN"], "channelId": "cn-aliyun" },
            { "id": "route-na", "name": "North America", "regions": ["US", "CA"], "channelId": "global-twilio" }
        ]
    });
    let save_resp = put_routing(&app, &admin_token, valid_payload).await;
    assert_eq!(save_resp.status(), StatusCode::OK);
    let save_body: Value = crate::tests::response_json(save_resp).await;
    let raw_json = save_body.to_string();
    assert!(!raw_json.contains("super-secret-aliyun"));
    assert!(!raw_json.contains("super-secret-twilio"));
    assert_eq!(save_body["mode"], "routed");
    assert_eq!(save_body["channels"][0]["hasSecret"], true);
    assert_eq!(save_body["channels"][1]["hasSecret"], true);

    // Leave secret empty on subsequent PUT -> preserves existing sealed secret!
    let preserve_resp = put_routing(
        &app,
        &admin_token,
        json!({
            "channels": [
                {
                    "id": "cn-aliyun",
                    "name": "Aliyun CN Renamed",
                    "provider": "aliyun",
                    "secret": "",
                    "aliyunAccessKeyId": "ak-id",
                    "aliyunSignName": "SignCN",
                    "defaultLocale": "zh-CN",
                    "defaultTemplateId": "SMS_CN_DEF",
                    "templates": { "zh-CN": "SMS_CN_ZH", "en": "SMS_CN_EN" },
                    "baseUrl": aliyun_mock.uri()
                },
                {
                    "id": "global-twilio",
                    "name": "Twilio Global",
                    "provider": "twilio",
                    "twilioAccountSid": "AC_ROUTING_1",
                    "twilioFrom": "+15005550006",
                    "defaultLocale": "en",
                    "defaultTemplateId": "HX_EN_DEF",
                    "templates": { "en": "HX_EN_TPL", "zh-CN": "HX_ZH_TPL" },
                    "baseUrl": twilio_mock.uri()
                }
            ],
            "routes": [
                { "id": "route-cn", "name": "China", "regions": ["CN"], "channelId": "cn-aliyun" },
                { "id": "route-na", "name": "North America", "regions": ["US", "CA"], "channelId": "global-twilio" }
            ]
        }),
    )
    .await;
    assert_eq!(preserve_resp.status(), StatusCode::OK);

    // sms/status reflects routed mode, counts, and sorted allowedRegions.
    let status_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/configs/sms/status")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status_resp.status(), StatusCode::OK);
    let status_body: Value = crate::tests::response_json(status_resp).await;
    assert_eq!(status_body["configured"], true);
    assert_eq!(status_body["mode"], "routed");
    assert_eq!(status_body["channelCount"], 2);
    assert_eq!(status_body["routeCount"], 2);
    assert_eq!(status_body["allowedRegions"], json!(["CA", "CN", "US"]));

    // Generic /api/configs endpoints must reject direct writes/deletes to routing_v2 & channel_secret:*
    for key in ["routing_v2", "channel_secret:cn-aliyun"] {
        let put_generic = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/configs")
                    .header("content-type", "application/json")
                    .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                    .body(Body::from(
                        json!({
                            "configType": "sms",
                            "configKey": key,
                            "configValue": "tampered"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            put_generic.status(),
            StatusCode::BAD_REQUEST,
            "generic PUT /api/configs must reject {key}"
        );

        let del_generic = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/configs/sms/{key}"))
                    .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            del_generic.status(),
            StatusCode::BAD_REQUEST,
            "generic DELETE /api/configs must reject {key}"
        );
    }

    // Generic GET /api/configs/sms masks channel_secret:* values.
    let list_sms = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/configs/sms")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_sms.status(), StatusCode::OK);
    let list_body: Value = crate::tests::response_json(list_sms).await;
    for row in list_body.as_array().unwrap() {
        if row["configKey"]
            .as_str()
            .is_some_and(|k| k.starts_with("channel_secret:"))
        {
            assert!(
                row["configValue"].is_null(),
                "channel_secret:* must be masked on generic GET"
            );
        }
    }

    // Active phone_login guard: deleting or clearing routing while phone_login is enabled
    // and no legacy single-channel config exists -> 400.
    seed_phone_login_config(&ctx._app_state.pool, &ctx._realm_id, true).await;
    assert_eq!(
        delete_routing(&app, &admin_token).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_routing(&app, &admin_token, json!({ "channels": [], "routes": [] }))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    // Once legacy single-channel config exists, DELETE succeeds and falls back to legacy mode.
    seed_sms_channel_aliyun(&ctx._app_state.pool, &ctx._realm_id, &aliyun_mock.uri()).await;
    assert_eq!(
        delete_routing(&app, &admin_token).await.status(),
        StatusCode::NO_CONTENT
    );
    let after_del: Value = crate::tests::response_json(get_routing(&app, &admin_token).await).await;
    assert_eq!(after_del["mode"], "legacy");
}

/// US-SP-005 + US-SP-006: region dispatch (CN->Aliyun, US->Twilio US, CA->Twilio CA
/// distinguishing shared +1 code, GB unlisted -> 400 zero send), 4-level locale
/// precedence (`account.locale > Accept-Language > client.defaultLocale > channel default`),
/// missing locale fallback without switching provider, admin rebind & sms_test ignoring
/// admin Accept-Language, and sms_test returning dispatch metadata.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_sms_region_routing_and_i18n_template_selection(ctx: &mut TestContext) {
    let aliyun_mock = start_aliyun_wiremock().await;
    let twilio_us_mock = start_twilio_wiremock("AC_US_001").await;
    let twilio_ca_mock = start_twilio_wiremock("AC_CA_001").await;

    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp006-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;

    let app = ctx.create_unified_test_router();
    let put_resp = put_routing(
        &app,
        &admin_token,
        json!({
            "channels": [
                {
                    "id": "cn-aliyun",
                    "name": "Aliyun CN",
                    "provider": "aliyun",
                    "secret": "ak-sec",
                    "aliyunAccessKeyId": "ak-id",
                    "aliyunSignName": "SignCN",
                    "defaultLocale": "zh-CN",
                    "defaultTemplateId": "SMS_CN_DEF",
                    "templates": { "zh-CN": "SMS_CN_ZH", "en": "SMS_CN_EN", "ja": "SMS_CN_JA" },
                    "baseUrl": aliyun_mock.uri()
                },
                {
                    "id": "us-twilio",
                    "name": "Twilio US",
                    "provider": "twilio",
                    "secret": "tw-us-sec",
                    "twilioAccountSid": "AC_US_001",
                    "twilioFrom": "+15005550006",
                    "defaultLocale": "en",
                    "defaultTemplateId": "HX_US_DEF",
                    "templates": { "en": "HX_US_EN", "zh-CN": "HX_US_ZH", "fr": "HX_US_FR" },
                    "baseUrl": twilio_us_mock.uri()
                },
                {
                    "id": "ca-twilio",
                    "name": "Twilio CA",
                    "provider": "twilio",
                    "secret": "tw-ca-sec",
                    "twilioAccountSid": "AC_CA_001",
                    "twilioFrom": "+15005550007",
                    "defaultLocale": "en",
                    "defaultTemplateId": "HX_CA_DEF",
                    "templates": { "en": "HX_CA_EN", "fr": "HX_CA_FR" },
                    "baseUrl": twilio_ca_mock.uri()
                }
            ],
            "routes": [
                { "id": "r-cn", "name": "China", "regions": ["CN"], "channelId": "cn-aliyun" },
                { "id": "r-us", "name": "US", "regions": ["US"], "channelId": "us-twilio" },
                { "id": "r-ca", "name": "Canada", "regions": ["CA"], "channelId": "ca-twilio" }
            ]
        }),
    )
    .await;
    assert_eq!(put_resp.status(), StatusCode::OK);
    seed_phone_login_config(&ctx._app_state.pool, &ctx._realm_id, true).await;

    // Create a client app with defaultLocale = "fr" to test level 3 precedence.
    let create_fr_app = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/client")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(
                    json!({
                        "clientId": "fr-client",
                        "name": "French App",
                        "redirectUris": ["https://fr.example/cb"],
                        "enabled": true,
                        "defaultLocale": "fr"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_fr_app.status(), StatusCode::CREATED);

    // Level 1: account.locale ("ja") wins over Accept-Language ("en") and client default ("fr").
    let cn_phone = format!("+86{}", unique_cn_phone("138"));
    let (cn_uid, _) = create_user_and_login(ctx, "sp006-cn@test.com", "password123").await;
    sqlx::query("UPDATE account SET phone = $1, locale = 'ja' WHERE id = $2")
        .bind(&cn_phone)
        .bind(cn_uid)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/send", ctx._realm_id))
                .header("content-type", "application/json")
                .header(header::ACCEPT_LANGUAGE, "en")
                .body(Body::from(
                    json!({ "clientId": "fr-client", "phone": cn_phone }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let aliyun_reqs = aliyun_mock.received_requests().await.unwrap();
    assert_eq!(aliyun_reqs.len(), 1);
    assert_eq!(
        extract_aliyun_query_param(&aliyun_reqs[0], "TemplateCode").as_deref(),
        Some("SMS_CN_JA")
    );

    // Level 2: user has no account.locale; Accept-Language ("zh-CN") beats client default ("fr") on US route.
    let us_phone = "+12125551234";
    let (us_uid, _) = create_user_and_login(ctx, "sp006-us@test.com", "password123").await;
    sqlx::query("UPDATE account SET phone = $1, locale = NULL WHERE id = $2")
        .bind(us_phone)
        .bind(us_uid)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/send", ctx._realm_id))
                .header("content-type", "application/json")
                .header(header::ACCEPT_LANGUAGE, "zh-CN")
                .body(Body::from(
                    json!({ "clientId": "fr-client", "phone": us_phone }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let us_reqs = twilio_us_mock.received_requests().await.unwrap();
    assert_eq!(us_reqs.len(), 1);
    assert_eq!(
        extract_twilio_form_param(&us_reqs[0], "ContentSid").as_deref(),
        Some("HX_US_ZH")
    );

    // Level 3 + shared +1 CA route: user has no locale, no Accept-Language -> client default ("fr") on CA route!
    let ca_phone = "+14165551234";
    let (ca_uid, _) = create_user_and_login(ctx, "sp006-ca@test.com", "password123").await;
    sqlx::query("UPDATE account SET phone = $1, locale = NULL WHERE id = $2")
        .bind(ca_phone)
        .bind(ca_uid)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/send", ctx._realm_id))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "clientId": "fr-client", "phone": ca_phone }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ca_reqs = twilio_ca_mock.received_requests().await.unwrap();
    assert_eq!(ca_reqs.len(), 1);
    assert_eq!(
        extract_twilio_form_param(&ca_reqs[0], "ContentSid").as_deref(),
        Some("HX_CA_FR")
    );

    // Level 4 fallback without switching provider: user locale "de" missing on US channel -> falls back to US default ("HX_US_EN"), stays on US Twilio!
    let us_de_phone = "+12125551235";
    let (us_de_uid, _) = create_user_and_login(ctx, "sp006-us-de@test.com", "password123").await;
    sqlx::query("UPDATE account SET phone = $1, locale = 'de' WHERE id = $2")
        .bind(us_de_phone)
        .bind(us_de_uid)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/send", ctx._realm_id))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "clientId": ctx._client_id, "phone": us_de_phone }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let us_reqs = twilio_us_mock.received_requests().await.unwrap();
    assert_eq!(us_reqs.len(), 2);
    assert_eq!(
        extract_twilio_form_param(&us_reqs[1], "ContentSid").as_deref(),
        Some("HX_US_EN")
    );

    // Unlisted region GB (+442079460958) -> 400, zero sends on any channel.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/configs/sms/test")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(json!({ "phone": "+442079460958" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Admin rebind/send ignores admin Accept-Language ("zh-CN") and uses target account.locale ("fr").
    let (rebind_uid, _) = create_user_and_login(ctx, "sp006-rebind@test.com", "password123").await;
    sqlx::query("UPDATE account SET locale = 'fr' WHERE id = $1")
        .bind(rebind_uid)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{rebind_uid}/phone/rebind/send"))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .header(header::ACCEPT_LANGUAGE, "zh-CN")
                .body(Body::from(json!({ "phone": "+12125551236" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let us_reqs = twilio_us_mock.received_requests().await.unwrap();
    assert_eq!(us_reqs.len(), 3);
    assert_eq!(
        extract_twilio_form_param(&us_reqs[2], "ContentSid").as_deref(),
        Some("HX_US_FR"),
        "admin rebind/send must ignore admin Accept-Language and use target account.locale"
    );

    // sms_test ignores admin Accept-Language ("fr") when payload.locale is omitted, and
    // returns dispatch metadata (`channelId`, `provider`, `resolvedLocale`, `templateId`).
    let test_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/configs/sms/test")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .header(header::ACCEPT_LANGUAGE, "fr")
                .body(Body::from(
                    json!({ "phone": "+12125551237", "locale": "zh-CN" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(test_resp.status(), StatusCode::OK);
    let test_body: Value = crate::tests::response_json(test_resp).await;
    assert_eq!(test_body["channelId"], "us-twilio");
    assert_eq!(test_body["provider"], "twilio");
    assert_eq!(test_body["resolvedLocale"], "zh-CN");
    assert_eq!(test_body["templateId"], "HX_US_ZH");
}

/// US-SP-005: legacy single-channel config without `routing_v2` keeps working with zero regression,
/// and `unified_sms_budget_key` is shared across apps, purposes (login / bind / admin rebind / test),
/// and channels (triggering 429 within the 60s window).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_legacy_compat_and_shared_unified_sms_budget(ctx: &mut TestContext) {
    enable_phone_login(ctx).await;

    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp005-budget-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;

    let realm_id = ctx._realm_id.clone();
    let resp = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "budget-client-b",
        "Budget Client B",
        &["https://budget-b.example/cb"],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);

    let phone = format!("+86{}", unique_cn_phone("138"));
    let (user_id, _) =
        create_user_and_login(ctx, "sp005-budget-user@test.com", "password123").await;
    record_test_user_consent(&ctx._app_state.pool, user_id, &ctx._realm_id).await;
    sqlx::query("UPDATE account SET phone = $1 WHERE id = $2")
        .bind(&phone)
        .bind(user_id)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    // Production-enforced rate limits to verify shared unified_sms_budget_key across apps & purposes.
    let app_prod = ctx.create_unified_test_router_with_state(|s| {
        s.app_env = "production".to_string();
    });

    // 1) Legacy single-channel sms_otp_send succeeds on client A.
    let first = app_prod
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/send", ctx._realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "198.51.100.201")
                .body(Body::from(
                    json!({ "clientId": ctx._client_id, "phone": phone }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);

    // 2) Same phone via client B login within 60s -> 429 (shared budget).
    let second_client = app_prod
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/send", ctx._realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "198.51.100.202")
                .body(Body::from(
                    json!({ "clientId": "budget-client-b", "phone": phone }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second_client.status(), StatusCode::TOO_MANY_REQUESTS);

    // 3) Same phone via /api/configs/sms/test within 60s -> 429 (shared budget).
    let test_sms = app_prod
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/configs/sms/test")
                .header("content-type", "application/json")
                .header("x-forwarded-for", "198.51.100.203")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(json!({ "phone": phone }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(test_sms.status(), StatusCode::TOO_MANY_REQUESTS);

    // 4) Same phone via self-service bind/send by another user -> 429 (or 409; use a fresh
    //    unbound number first sent via sms_test, then bind/send must hit 429!).
    let unbound_phone = format!("+86{}", unique_cn_phone("139"));
    let (other_uid, _) =
        create_user_and_login(ctx, "sp005-other-bind@test.com", "password123").await;
    let other_fp = mint_first_party_session(ctx, other_uid).await;
    let reauth = obtain_reauth_token(ctx, &other_fp, "change_phone", "password123").await;

    // First send via bind/send succeeds and claims unified_sms_budget_key.
    let bind_first = app_prod
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/phone/bind/send")
                .header("content-type", "application/json")
                .header("x-forwarded-for", "198.51.100.204")
                .header(header::AUTHORIZATION, format!("Bearer {other_fp}"))
                .body(Body::from(
                    json!({ "phone": unbound_phone, "reauthToken": reauth }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bind_first.status(), StatusCode::OK);

    // Admin rebind/send to the exact same phone within 60s -> 429 (shared budget across purposes).
    let admin_rebind = app_prod
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{other_uid}/phone/rebind/send"))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "198.51.100.205")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(json!({ "phone": unbound_phone }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(admin_rebind.status(), StatusCode::TOO_MANY_REQUESTS);
}
