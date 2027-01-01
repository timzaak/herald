pub mod api_entities;
pub mod app_state;

use crate::observability::red_metrics::HTTPMetricsLayerBuilder;
use axum::routing::{get, post};
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{
        HeaderName, Method, Request,
        header::{ACCEPT, ACCEPT_LANGUAGE, AUTHORIZATION, CONTENT_TYPE},
    },
};
use opentelemetry::global;
use serde::Serialize;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tower::ServiceBuilder;
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use super::points::routes;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::application::http::auth::identity_middleware::{
    inject_token_identity, require_admin_console_token,
};
use crate::application::http::state::AppState;

/// The internal simulation routes (points quota grant/revoke +
/// the payment-attempt fulfill) are mounted only when the shared
/// `INTERNAL_API_KEY` secret is configured. With the variable unset — the
/// production compose default — they are not mounted at all:
/// fail-closed-by-absence instead of relying solely on the middleware's
/// per-request 401. A deployment that deliberately configures a strong
/// secret (weak values rejected by `validate_security`) gets the routes plus
/// the middleware gate; the demo environment sets one for its e2e suites.
fn internal_routes_if_configured() -> axum::Router<AppState> {
    let configured = std::env::var("INTERNAL_API_KEY")
        .ok()
        .is_some_and(|key| !key.trim().is_empty());
    if configured {
        routes::internal_public_routes().merge(billing::billing_internal_routes())
    } else {
        axum::Router::new()
    }
}

fn origin_is_allowed(origin: &str, frontend_url: &str, rows: &[serde_json::Value]) -> bool {
    origin == frontend_url
        || rows.iter().any(|origins| {
            origins.as_array().is_some_and(|origins| {
                origins
                    .iter()
                    .any(|allowed| allowed.as_str() == Some(origin))
            })
        })
}

fn snapshot_origin_is_allowed(
    origin: &str,
    frontend_url: &str,
    realm_id: Option<&str>,
    rows: &[(String, serde_json::Value)],
) -> bool {
    rows.iter().any(|(row_realm, origins)| {
        realm_id.is_none_or(|realm| realm == row_realm)
            && origin_is_allowed(origin, frontend_url, std::slice::from_ref(origins))
    })
}

/// Extract the realm id from request paths that encode it as the first route
/// parameter. Returns `None` for realm-less routes whose realm is carried by
/// the Bearer token (or that have no realm at all): the admin-console
/// prefixes (`/api/users`, `/api/roles`, `/api/legal/admin`, …), `/api/auth`
/// (browser-token routes), and the personal-center `/api/user/*` routes.
/// CORS runs before auth, so for these routes the realm cannot be recovered
/// from the path; the predicate then falls back to a realm-agnostic
/// scan of every enabled Client App's `allowed_origins`.
fn extract_realm_id_from_path(path: &str) -> Option<&str> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 4 {
        return None;
    }
    if parts.get(2) == Some(&"saml") && parts.get(3) == Some(&"idp") {
        return parts.get(4).copied();
    }
    if parts.get(2) == Some(&"identity-center") {
        return None;
    }
    // Legal: public reads carry the realm at segment 4 (static `public`
    // segment); admin is session-scoped (realm in the token).
    if parts.get(2) == Some(&"legal") {
        if parts.get(3) == Some(&"public") {
            return parts.get(4).copied();
        }
        if parts.get(3) == Some(&"admin") {
            return None;
        }
    }
    // These prefixes carry the realm in the Bearer token, not the URL; treat
    // them as realm-less so the next route word isn't misread as a realm id.
    if matches!(
        parts.get(2),
        Some(&"user")
            | Some(&"users")
            | Some(&"roles")
            | Some(&"permission")
            | Some(&"configs")
            | Some(&"client")
            | Some(&"api-keys")
            | Some(&"oauth-configs")
            | Some(&"audit")
            | Some(&"dashboard")
            | Some(&"points")
            | Some(&"bill")
    ) {
        return None;
    }
    // js-sdk session sub-routes are realm-less; misreading their 4th segment
    // as a realm id would break CORS on refresh/logout/status.
    if parts.get(2) == Some(&"auth")
        && matches!(
            parts.get(3),
            Some(&"browser-token") | Some(&"logout") | Some(&"status")
        )
    {
        return None;
    }
    // /api/<prefix>/{realmId}/... — realm is the 3rd path segment.
    parts.get(3).copied()
}

#[cfg(test)]
mod cors_origin_tests {
    use super::{extract_realm_id_from_path, origin_is_allowed, snapshot_origin_is_allowed};

    #[test]
    fn cors_origin_maps_frontend_and_enabled_client_origin_candidates() {
        let rows = vec![serde_json::json!(["https://app.example.com"])];
        assert!(origin_is_allowed(
            "https://console.example.com",
            "https://console.example.com",
            &[]
        ));
        assert!(origin_is_allowed(
            "https://app.example.com",
            "https://console.example.com",
            &rows
        ));
        assert!(!origin_is_allowed(
            "https://evil.example.com",
            "https://console.example.com",
            &rows
        ));
    }

    #[test]
    fn cors_extracts_realm_id_from_api_paths() {
        assert_eq!(
            extract_realm_id_from_path("/api/saml/idp/acme/metadata"),
            Some("acme")
        );
        assert_eq!(
            extract_realm_id_from_path("/api/identity-center/groups"),
            None
        );
        assert_eq!(
            extract_realm_id_from_path("/api/oauth/acme/authorize"),
            Some("acme")
        );
        // Static `public` segment wins even for realms named "public"/"admin";
        // admin is realm-less.
        assert_eq!(
            extract_realm_id_from_path("/api/legal/public/acme/agreements"),
            Some("acme")
        );
        assert_eq!(
            extract_realm_id_from_path("/api/legal/public/public/agreements"),
            Some("public")
        );
        assert_eq!(
            extract_realm_id_from_path("/api/legal/admin/agreements"),
            None
        );
        assert_eq!(extract_realm_id_from_path("/api/user/consent/status"), None);
        assert_eq!(extract_realm_id_from_path("/api/permission/check"), None);
        assert_eq!(extract_realm_id_from_path("/api/auth"), None);
        assert_eq!(extract_realm_id_from_path("/api/users"), None);
        assert_eq!(extract_realm_id_from_path("/api/users/abc/roles"), None);
        assert_eq!(extract_realm_id_from_path("/api/roles/define"), None);
        assert_eq!(
            extract_realm_id_from_path("/api/configs/email/status"),
            None
        );
        assert_eq!(extract_realm_id_from_path("/api/oauth-configs"), None);
        assert_eq!(extract_realm_id_from_path("/api/dashboard/stats"), None);
        assert_eq!(extract_realm_id_from_path("/api/audit"), None);
        assert_eq!(extract_realm_id_from_path("/api/points/wallets"), None);
        assert_eq!(extract_realm_id_from_path("/api/bill/subscriptions"), None);
        // js-sdk session endpoints: 4th segment is a route word, not a realm id.
        assert_eq!(
            extract_realm_id_from_path("/api/auth/browser-token/refresh"),
            None
        );
        assert_eq!(
            extract_realm_id_from_path("/api/auth/browser-token/switch-client"),
            None
        );
        assert_eq!(extract_realm_id_from_path("/api/auth/logout"), None);
        assert_eq!(extract_realm_id_from_path("/api/auth/status"), None);
        // Realm-carrying /api/auth login routes keep resolving the realm.
        assert_eq!(
            extract_realm_id_from_path("/api/auth/acme/login"),
            Some("acme")
        );
        // Personal-center: realm in the token; a route word misread as a
        // realm id would break CORS.
        assert_eq!(extract_realm_id_from_path("/api/user/profile"), None);
        assert_eq!(
            extract_realm_id_from_path("/api/user/change-password"),
            None
        );
        assert_eq!(extract_realm_id_from_path("/api/user/reauth"), None);
        assert_eq!(extract_realm_id_from_path("/api/user"), None);
    }

    #[test]
    fn cors_snapshot_keeps_realm_scoping_without_per_request_queries() {
        // WHY: the process-wide snapshot removes a DB amplification path, but
        // realm-scoped routes must still ignore another tenant's origins.
        let rows = vec![
            (
                "acme".to_string(),
                serde_json::json!(["https://acme.example"]),
            ),
            (
                "other".to_string(),
                serde_json::json!(["https://other.example"]),
            ),
        ];
        assert!(snapshot_origin_is_allowed(
            "https://acme.example",
            "https://console.example",
            Some("acme"),
            &rows,
        ));
        assert!(!snapshot_origin_is_allowed(
            "https://other.example",
            "https://console.example",
            Some("acme"),
            &rows,
        ));
        assert!(snapshot_origin_is_allowed(
            "https://other.example",
            "https://console.example",
            None,
            &rows,
        ));
    }
}
use crate::application::http::{
    admin, api_keys, audit, auth, billing, client_apps, dashboard, legal, oauth, permission,
    points, public_config, realm, realm_config, user, users,
};
use herald_api_admin::webhooks;

/// Health check response schema
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct HealthCheckResponse {
    /// Overall service status: "healthy" or "unhealthy"
    pub status: String,
    /// PostgreSQL connection status
    pub database: bool,
    /// Redis connection status
    pub redis: bool,
    /// Service version from Cargo.toml
    pub version: String,
    /// Service uptime in seconds since startup
    pub uptime: u64,
    /// Current timestamp in RFC3339 format
    pub timestamp: String,
}

/// Local OpenAPI spec for modules remaining in the api crate
/// Sub-crate specs are merged at runtime via build_openapi_spec()
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Herald API",
        version = env!("CARGO_PKG_VERSION"),
        description = "Herald Authentication & Authorization Platform API",
        license(name = "MIT")
    ),
    paths(
        realm_config::list_realm_configs,
        realm_config::list_realm_configs_by_type,
        realm_config::get_realm_config,
        realm_config::upsert_realm_config,
        realm_config::batch_upsert_realm_configs,
        realm_config::delete_realm_config,
        realm_config::email_status,
        realm_config::email_test,
        realm_config::email_templates::list_email_templates,
        realm_config::email_templates::upsert_email_template,
        realm_config::email_templates::delete_email_template,
        realm_config::email_templates::preview_email_template,
        realm_config::sms_status,
        realm_config::sms_test,
        realm_config::sms_routing::get_sms_routing_config,
        realm_config::sms_routing::upsert_sms_routing_config,
        realm_config::sms_routing::delete_sms_routing_config,
        realm::crud::list_realms,
        realm::crud::list_realms_paginated,
        realm::crud::get_realm,
        realm::crud::create_realm,
        realm::crud::update_realm,
        // Not exposed yet: keep in sync with the dormant DELETE route in
        // realm::realm_router (test-only until it ships).
        // realm::crud::delete_realm,
        user::permissions::get_user_permissions,
        user::roles::get_user_roles,
        user::get_profile,
        user::update_profile,
        user::change_password,
        user::get_my_attributes,
        user::set_my_attributes,
        user::update_my_locale,
        user::delete_account::delete_account,
        realm::totp_config::handle_update_realm_totp_config,
        realm::totp_config::handle_get_realm_totp_config,
        realm::passkey_config::handle_update_realm_passkey_config,
        realm::passkey_config::handle_get_realm_passkey_config,
        realm::email_otp_config::handle_update_realm_email_otp_config,
        realm::email_otp_config::handle_get_realm_email_otp_config,
        realm::phone_login_config::handle_update_realm_phone_login_config,
        realm::phone_login_config::handle_get_realm_phone_login_config,
        realm::white_label_config::handle_get_white_label_config,
        realm::white_label_config::handle_save_white_label_draft,
        realm::white_label_config::handle_discard_white_label_draft,
        realm::white_label_config::handle_publish_white_label_config,
        realm::white_label_config::handle_restore_white_label_config,
        realm::custom_domain_config::handle_get_custom_domain_config,
        realm::custom_domain_config::handle_update_custom_domain_config,
        realm::custom_domain_config::handle_custom_domain_authorize,
        public_config::get_public_config,
        public_config::resolve_custom_domain,
        legal::list_agreements,
        legal::get_agreement,
        legal::get_consent_status,
        legal::record_consent,
        legal::admin_list_agreements,
        legal::admin_get_version,
        legal::admin_publish_custom,
        legal::admin_revert_to_default,
        legal::admin_get_draft,
        legal::admin_save_draft,
        legal::admin_publish_from_draft,
        legal::admin_discard_draft,
        legal::admin_get_legal_settings,
        legal::admin_update_legal_settings,
        health_check,
    ),
    components(
        schemas(
            api_entities::ErrorResponse,
            api_entities::PageResponse<points::types::PointsWalletResponse>,
            api_entities::PageResponse<points::types::PointsTransactionResponse>,
            api_entities::PageResponse<realm::RealmResponse>,
            user::profile::ChangePasswordRequest,
            user::profile::UserProfile,
            user::profile::UpdateProfileRequest,
            user::profile_attributes::UserAttributeEntrySelfDto,
            user::profile_attributes::UserAttributesSelfDto,
            user::profile_attributes::AttributeValueSelfWire,
            user::profile_attributes::SetMyAttributesRequest,
            user::delete_account::DeleteAccountRequest,
            user::permissions::UserPermissionsResponse,
            user::roles::UserProfileRolesResponse,
            realm_config::UpsertRealmConfigValidator,
            realm_config::BatchUpsertRealmConfigValidator,
            realm_config::RealmConfigResponse,
            realm_config::EmailStatusResponse,
            realm_config::EmailTestRequest,
            realm_config::EmailTestResponse,
            realm_config::email_templates::EmailTemplateContent,
            realm_config::email_templates::EmailTemplateSlotResponse,
            realm_config::email_templates::EmailTemplatePreviewRequest,
            realm_config::email_templates::EmailTemplateDeleteResponse,
            realm_config::email_templates::EmailTemplateValidationErrorResponse,
            realm_config::SmsStatusResponse,
            realm_config::SmsTestRequest,
            realm_config::SmsTestResponse,
            realm_config::sms_routing::SmsChannelResponse,
            realm_config::sms_routing::SmsChannelInput,
            realm_config::sms_routing::SmsRegionRouteDto,
            realm_config::sms_routing::SmsRoutingConfigResponse,
            realm_config::sms_routing::UpsertSmsRoutingConfigRequest,
            realm::ListRealmsResponse,
            realm::ListRealmsPaginatedQuery,
            realm::CreateRealmValidator,
            realm::UpdateRealmValidator,
            realm::RealmResponse,
            herald_api_base::application::http::common::pagination::PaginationMeta,
            realm::totp_config::UpdateRealmTotpConfigRequest,
            realm::totp_config::UpdateRealmTotpConfigResponse,
            realm::totp_config::GetRealmTotpConfigResponse,
            realm::totp_config::RealmTotpStatisticsResponse,
            realm::passkey_config::UpdateRealmPasskeyConfigRequest,
            realm::passkey_config::UpdateRealmPasskeyConfigResponse,
            realm::passkey_config::GetRealmPasskeyConfigResponse,
            realm::email_otp_config::UpdateRealmEmailOtpConfigRequest,
            realm::email_otp_config::UpdateRealmEmailOtpConfigResponse,
            realm::email_otp_config::GetRealmEmailOtpConfigResponse,
            realm::phone_login_config::PhoneLoginConfigRequest,
            realm::phone_login_config::PhoneLoginConfigResponse,
            realm::white_label_config::WhiteLabelBackground,
            realm::white_label_config::WhiteLabelBackgroundType,
            realm::white_label_config::WhiteLabelConfig,
            realm::white_label_config::UpdateWhiteLabelConfigRequest,
            realm::white_label_config::WhiteLabelConfigStateResponse,
            realm::white_label_config::SaveWhiteLabelDraftResponse,
            realm::white_label_config::WhiteLabelLifecycleResponse,
            realm::custom_domain_config::CustomDomainConfigStateResponse,
            realm::custom_domain_config::UpdateCustomDomainConfigRequest,
            realm::custom_domain_config::CustomDomainUpdateResponse,
            realm::custom_domain_config::CustomDomainAuthorizeResponse,
            realm::custom_domain_config::CustomDomainHostQuery,
            herald_core::domain::realm_config::CustomDomainConfig,
            herald_core::domain::realm_config::CustomDomainStatus,
            public_config::PublicConfigResponse,
            public_config::ResolveCustomDomainResponse,
            public_config::PublicWhiteLabelConfig,
            public_config::RegistrationConfig,
            public_config::OAuthProviderInfo,
            legal::LegalAgreementDetail,
            legal::AgreementsResponse,
            legal::ConsentStatusResponse,
            legal::RecordConsentRequest,
            legal::RecordConsentItem,
            legal::LegalAgreementVersionSummary,
            legal::LegalAgreementVersionDetailResponse,
            legal::AdminAgreementView,
            legal::AdminAgreementsResponse,
            legal::PublishCustomRequest,
            legal::PublishVersionResponse,
            legal::LegalAgreementDraftResponse,
            legal::SaveDraftRequest,
            legal::PublishFromDraftRequest,
            legal::LegalSettingsResponse,
            legal::UpdateLegalSettingsRequest,
            legal::UpdateLegalSettingsResponse,
            herald_core::domain::legal::entities::AgreementType,
            herald_core::domain::legal::entities::AgreementSource,
            HealthCheckResponse,
        )
    ),
    tags(
        (name = "auth", description = "Authentication & authorization APIs"),
        (name = "user", description = "User personal center APIs"),
        (name = "users", description = "User management APIs (admin)"),
        (name = "oauth", description = "OAuth provider authentication APIs"),
        (name = "realm_config", description = "Realm configuration management APIs"),
        (name = "realms", description = "Realm management APIs"),
        (name = "api-keys", description = "Realm API key management APIs"),
        (name = "client", description = "OAuth client application management APIs"),
        (name = "permission", description = "Permission policy and role assignment APIs"),
        (name = "permission-definitions", description = "Permission definition management APIs"),
        (name = "role-definitions", description = "Role definition management APIs"),
        (name = "billing", description = "Billing and subscription management APIs"),
        (name = "billing.payment-providers", description = "Payment provider configuration APIs"),
        (name = "billing-invoice", description = "Invoice and credit note management APIs"),
        (name = "points", description = "Points and virtual currency APIs"),
        (name = "ext", description = "External API (API Key authentication)"),
        (name = "system", description = "System health and monitoring APIs"),
        (name = "audit", description = "Audit log query APIs"),
        (name = "dashboard", description = "Dashboard statistics APIs"),
        (name = "device", description = "OAuth Device Authorization Grant APIs"),
        (name = "legal", description = "Legal agreements and user consent APIs")
    )
)]
pub struct ApiDoc;

/// Build the complete OpenAPI spec by merging local paths with sub-crate specs
pub fn build_openapi_spec() -> utoipa::openapi::OpenApi {
    let mut spec = ApiDoc::openapi()
        .merge_from(herald_api_auth::ApiDoc::openapi())
        .merge_from(herald_api_admin::ApiDoc::openapi())
        .merge_from(herald_api_billing::ApiDoc::openapi())
        .merge_from(herald_api_oauth::ApiDoc::openapi())
        .merge_from(herald_api_points::ApiDoc::openapi())
        .merge_from(herald_api_ext::ApiDoc::openapi());

    // Operations annotate themselves with `security(("bearer_auth"|"api_key" = []))`,
    // but utoipa's `#[openapi(components(...))]` only registers schemas/responses — not security
    // schemes. Without matching `components.securitySchemes`, the generated spec references scheme
    // ids that never resolve, and consumers like the fumadocs-openapi playground crash reading
    // `.deprecated` on the undefined scheme. Register them here, against the real mechanisms:
    // `bearer_auth` reads the Authorization header; `api_key` reads X-API-Key.
    let components = spec.components.get_or_insert_with(Default::default);
    components.security_schemes.insert(
        "bearer_auth".to_string(),
        utoipa::openapi::RefOr::T(utoipa::openapi::security::SecurityScheme::Http(
            utoipa::openapi::security::Http::new(utoipa::openapi::security::HttpAuthScheme::Bearer),
        )),
    );
    components.security_schemes.insert(
        "api_key".to_string(),
        utoipa::openapi::RefOr::T(utoipa::openapi::security::SecurityScheme::ApiKey(
            utoipa::openapi::security::ApiKey::Header(
                utoipa::openapi::security::ApiKeyValue::with_description(
                    "X-API-Key",
                    "Client-app API key (third-party external API).",
                ),
            ),
        )),
    );

    spec
}

pub fn create_router(
    state: Arc<AppState>,
    frontend_url: String,
    static_dir: Option<String>,
    real_ip_config: herald_api_base::application::http::real_ip::RealIpConfig,
) -> Router {
    // frontend_url is validated in main.rs before this function is called.
    let cors_state = state.clone();
    let cors_frontend_url = frontend_url.clone();
    // CORS is not an authorization boundary: a process-local snapshot avoids
    // per-request DB queries, and fake realm paths cannot force one query
    // per distinct path.
    let cors_origins = Arc::new(tokio::sync::Mutex::new(
        None::<(Instant, Vec<(String, serde_json::Value)>)>,
    ));
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::async_predicate(move |origin, parts| {
            let state = cors_state.clone();
            let frontend_url = cors_frontend_url.clone();
            let cors_origins = cors_origins.clone();
            // Extract the realm id before the async block so we do not borrow `parts`.
            let realm_id = extract_realm_id_from_path(parts.uri.path()).map(String::from);
            async move {
                let Ok(origin) = origin.to_str() else {
                    return false;
                };
                if origin == frontend_url {
                    return true;
                }
                let mut snapshot = cors_origins.lock().await;
                let expired = snapshot
                    .as_ref()
                    .is_none_or(|(loaded_at, _)| loaded_at.elapsed() >= Duration::from_secs(30));
                if expired {
                    match sqlx::query_as::<_, (String, serde_json::Value)>(
                        "SELECT realm_id, allowed_origins FROM client_app WHERE enabled = true",
                    )
                    .fetch_all(&state.pool)
                    .await
                    {
                        Ok(rows) => *snapshot = Some((Instant::now(), rows)),
                        Err(error) => {
                            tracing::warn!(%error, "Dynamic CORS origin snapshot refresh failed");
                            return false;
                        }
                    }
                }
                let rows = &snapshot.as_ref().expect("snapshot populated above").1;
                snapshot_origin_is_allowed(origin, &frontend_url, realm_id.as_deref(), rows)
            }
        }))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            AUTHORIZATION,
            CONTENT_TYPE,
            ACCEPT,
            ACCEPT_LANGUAGE,
            HeaderName::from_static("x-request-id"),
        ])
        .allow_credentials(false)
        .expose_headers([HeaderName::from_static("x-request-id")]);

    let api_routes = create_api_routes(state.clone());

    let request_id_header_name = HeaderName::from_static("x-request-id");

    // Meter from the global provider (metrics always on); the library emits
    // `http.route` itself; the extractor adds `error.type` on 5xx (governance
    // in observability::metrics_extractor).
    let red_extractor = crate::observability::metrics_extractor::RedAttributeExtractor::new();
    let red_layer = HTTPMetricsLayerBuilder::builder()
        .with_meter(global::meter("herald-api"))
        .with_request_extractor::<_, axum::body::Body>(red_extractor.clone())
        .with_response_extractor::<_, axum::body::Body>(red_extractor)
        .build()
        // Builder only errs on a missing meter, which was just provided.
        .expect("RED metrics layer build: meter was just provided");

    let router = Router::new()
        .merge(api_routes.with_state((*state).clone()))
        .route("/health", get(health_check).with_state(state.clone()))
        .merge(SwaggerUi::new("/swagger").url("/api-docs/openapi.json", build_openapi_spec()))
        .layer(
            ServiceBuilder::new()
                .layer(SetRequestIdLayer::new(
                    request_id_header_name.clone(),
                    MakeRequestUuid,
                ))
                // Make the generated id available to structured API error bodies.
                .layer(axum::middleware::from_fn(
                    herald_api_base::application::http::request_context::bind_request_id,
                ))
                .layer(PropagateRequestIdLayer::new(request_id_header_name.clone()))
                // Mount order request-id → RED → trace → CORS: RED must precede
                // TraceLayer so `http.route` is recorded on the same request the
                // span describes.
                .layer(red_layer)
                // Span created at request start, `MatchedPath` may be unset: use
                // the route template or the "UNMATCHED" sentinel — never the raw
                // path (governance).
                .layer(
                    TraceLayer::new_for_http().make_span_with(move |request: &Request<_>| {
                        let request_id = request
                            .headers()
                            .get(&request_id_header_name)
                            .and_then(|v| v.to_str().ok())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("-")
                            .to_owned();
                        let method = request.method().as_str();
                        let route = request
                            .extensions()
                            .get::<axum::extract::MatchedPath>()
                            .map(|m| m.as_str().to_owned())
                            .unwrap_or_else(|| "UNMATCHED".to_owned());
                        tracing::info_span!(
                            "http.request",
                            method = method,
                            http.route = %route,
                            // Low-cardinality correlation key, present even with traces off.
                            request_id = %request_id,
                        )
                    }),
                )
                .layer(cors),
        )
        // `ClientIp` extractor config; applied last so it covers every route
        // (health, swagger, static fallback included).
        .layer(Extension(real_ip_config));

    if let Some(dir) = static_dir {
        tracing::info!("Serving static files from: {}", dir);
        let index_html = format!("{}/index.html", dir.trim_end_matches('/'));
        let static_router = Router::new()
            .fallback_service(ServeDir::new(&dir).fallback(ServeFile::new(index_html)))
            .layer(axum::middleware::map_response(
                |mut response: axum::response::Response| async move {
                    let headers = response.headers_mut();
                    headers.insert(
                        axum::http::header::X_FRAME_OPTIONS,
                        axum::http::HeaderValue::from_static("DENY"),
                    );
                    headers.insert(
                        axum::http::header::CONTENT_SECURITY_POLICY,
                        axum::http::HeaderValue::from_static("frame-ancestors 'none'"),
                    );
                    response
                },
            ));
        router.fallback_service(static_router)
    } else {
        router
    }
}

/// Create API routes for both production and testing
///
/// This function extracts the core API routing logic so it can be reused
/// in both production (create_router) and test (create_unified_test_router) contexts.
/// This eliminates code duplication and ensures route consistency.
///
/// # Arguments
///
/// * `state` - Application state shared across all routes
///
/// # Returns
///
/// A configured Router with all API routes (no middleware layers)
pub fn create_api_routes(state: Arc<AppState>) -> Router<AppState> {
    use axum::middleware::from_fn_with_state;

    let auth_routes = auth::auth_router();
    let admin_routes = admin::admin_router_with_middleware((*state).clone());
    let realm_routes = realm::realm_router();
    let billing_routes = billing::billing_routes();
    let billing_browser_routes = billing::billing_browser_routes();
    let audit_routes = audit::audit_router();

    // Currently empty; wiring point for any future test-only billing routes.
    let billing_test_routes = billing::billing_test_routes();

    let router = Router::new()
        // Public configuration endpoint (no authentication required) - must come before other nested routes
        .route(
            "/api/public-config/custom-domain/resolve",
            get(super::public_config::resolve_custom_domain),
        )
        .route(
            "/api/public-config/{realmId}",
            get(super::public_config::get_public_config),
        )
        // Internal ask endpoint: top-level (no Bearer middleware), X-Herald-Ask-Key
        // checked in-handler; must never disclose realm identity (the public
        // resolve endpoint stays separate).
        .route(
            "/api/internal/custom-domain/authorize",
            get(realm::custom_domain_config::handle_custom_domain_authorize),
        )
        // Internal OIDC signing-key rotation: X-Herald-Ask-Key checked
        // in-handler (mirrors the ask gate above).
        .route(
            "/api/internal/oidc/signing-key/rotate",
            post(oauth::oidc_rotate_signing_key),
        )
        // Public legal reads behind a static `public` segment so the realm id
        // never competes with the admin nest (static beats {realmId}).
        .route(
            "/api/legal/public/{realmId}/agreements",
            get(legal::list_agreements),
        )
        .route(
            "/api/legal/public/{realmId}/agreements/{agreementType}",
            get(legal::get_agreement),
        )
        .route(
            "/api/oauth/{realmId}/authorize",
            get(oauth::oauth_authorize),
        )
        .route("/api/oauth/{realmId}/token", post(oauth::oauth_token))
        // Gated MCP client registration (RFC 7591, DEC-mcp-server-007): hands
        // the preset herald-mcp public client to validated MCP clients;
        // advertised as registration_endpoint in the AS metadata.
        .route(
            "/api/oauth/{realmId}/mcp/register",
            post(oauth::mcp_client_registration),
        )
        // OIDC discovery + JWKS: static segments win over the parameterized
        // {provider} routes; handlers apply per-IP rate limiting.
        .route(
            "/api/oauth/{realmId}/.well-known/openid-configuration",
            get(oauth::oidc_discovery),
        )
        .route(
            "/api/oauth/{realmId}/.well-known/jwks.json",
            get(oauth::oidc_jwks),
        )
        // Userinfo + third-party consent probe/decision behind the shared
        // identity middleware; the consent pair drives silent continuation vs
        // consent UI vs login forward.
        .nest(
            "/api/oauth/{realmId}",
            Router::new()
                .route(
                    "/userinfo",
                    get(oauth::oidc_userinfo).post(oauth::oidc_userinfo),
                )
                .route(
                    "/consent",
                    get(oauth::oauth_consent_probe).post(oauth::oauth_consent_decision),
                )
                .route(
                    "/consent/{clientId}",
                    axum::routing::delete(oauth::oauth_consent_revoke),
                )
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .route(
            "/api/oauth/{realmId}/consent/ticket",
            post(oauth::oauth_consent_ticket_exchange),
        )
        .route(
            "/api/oauth/{realmId}/{provider}/login",
            get(oauth::oauth_login),
        )
        // Apple's web jump uses response_mode=form_post: accept both the
        // redirect query (GET) and the form submission (POST).
        .route(
            "/api/oauth/{realmId}/{provider}/callback",
            get(oauth::oauth_callback).post(oauth::oauth_callback_form),
        )
        .route(
            "/api/oauth/{realmId}/wechat/login",
            get(oauth::wechat_login),
        )
        .route(
            "/api/oauth/{realmId}/wechat/callback",
            get(oauth::wechat_callback),
        )
        .route(
            "/api/oauth/{realmId}/wechat-miniprogram/login",
            post(oauth::wechat_miniprogram_login),
        )
        // Google One Tap (GIS ID Token) login — no redirect, direct POST.
        .route(
            "/api/oauth/{realmId}/google/one-tap",
            post(oauth::google_one_tap),
        )
        // Apple native login: the iOS app submits the
        // ASAuthorizationAppleIDProvider identityToken for server-side verification.
        .route(
            "/api/oauth/{realmId}/apple/native-login",
            post(oauth::apple_native_login),
        )
        .route(
            "/api/device/{realmId}/authorize",
            post(oauth::device_authorize),
        )
        .route("/api/device/{realmId}/token", post(oauth::device_token))
        .nest(
            "/api/device/{realmId}",
            Router::new()
                .route("/verify", post(oauth::device_verify))
                .route("/confirm", post(oauth::device_confirm))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .nest(
            "/api/oauth-configs",
            Router::new()
                .route(
                    "/",
                    get(oauth::list_oauth_configs).post(oauth::create_oauth_config),
                )
                .route(
                    "/{providerType}",
                    get(oauth::get_oauth_config)
                        .put(oauth::update_oauth_config)
                        .delete(oauth::delete_oauth_config),
                )
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Realm Config: realm is session-derived (token pins it); no {realmId}
        // path parameter.
        .nest(
            "/api/configs",
            Router::new()
                .route(
                    "/",
                    get(realm_config::list_realm_configs).put(realm_config::upsert_realm_config),
                )
                .route("/batch", post(realm_config::batch_upsert_realm_configs))
                // Email status and test routes (must be before parameterized {configType} routes)
                .route("/email/status", get(realm_config::email_status))
                .route("/email/test", post(realm_config::email_test))
                .route(
                    "/email/templates",
                    get(realm_config::email_templates::list_email_templates),
                )
                .route(
                    "/email/templates/preview",
                    post(realm_config::email_templates::preview_email_template),
                )
                .route(
                    "/email/templates/{templateType}",
                    axum::routing::put(realm_config::email_templates::upsert_email_template)
                        .delete(realm_config::email_templates::delete_email_template),
                )
                // SMS status/test/routing (must equally precede {configType} routes)
                .route("/sms/status", get(realm_config::sms_status))
                .route("/sms/test", post(realm_config::sms_test))
                .route(
                    "/sms/routing",
                    get(realm_config::sms_routing::get_sms_routing_config)
                        .put(realm_config::sms_routing::upsert_sms_routing_config)
                        .delete(realm_config::sms_routing::delete_sms_routing_config),
                )
                .route(
                    "/{configType}",
                    get(realm_config::list_realm_configs_by_type),
                )
                .route(
                    "/{configType}/{configKey}",
                    get(realm_config::get_realm_config).delete(realm_config::delete_realm_config),
                )
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .route(
            "/api/saml/idp/{realmId}/metadata",
            get(herald_api_auth::saml_idp::metadata),
        )
        .route(
            "/api/saml/idp/{realmId}/sso",
            get(herald_api_auth::saml_idp::sso),
        )
        .route(
            "/api/saml/idp/{realmId}/transactions/{txId}/passive-abort",
            post(herald_api_auth::saml_idp::abort),
        )
        .nest(
            "/api/auth/{realmId}/saml-idp",
            Router::new()
                .route(
                    "/transactions/{txId}",
                    get(herald_api_auth::saml_idp::probe),
                )
                .route(
                    "/transactions/{txId}/decision",
                    post(herald_api_auth::saml_idp::decide),
                )
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .nest("/api/auth/{realmId}", auth_routes)
        .nest("/api/auth", herald_api_auth::browser_token_router())
        .nest(
            "/api/auth",
            herald_api_auth::token_router()
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // /check: authenticated self-introspection; the handler additionally
        // requires the probed token to belong to the caller.
        .route(
            "/api/permission/check",
            axum::routing::post(crate::application::http::admin::permission::check_permission)
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .nest(
            "/api/permission",
            permission::permission_router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .nest(
            "/api/client",
            client_apps::router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .nest(
            "/api/api-keys",
            api_keys::router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Realm is session-derived; per-handler checks use
        // webhooks.view / webhooks.manage.
        .nest(
            "/api/webhooks",
            webhooks::router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Realm is session-derived; per-handler checks use settings.view/manage.
        // Value faces live under /api/users and /api/user/profile.
        .nest(
            "/api/user-attributes",
            herald_api_admin::user_attributes::router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Realm is session-derived; per-handler checks use settings.view/manage.
        .nest(
            "/api/mcp-resources",
            herald_api_admin::mcp_resources::router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .nest(
            "/api/identity-center",
            herald_api_admin::identity_center::router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .nest("/api/roles", admin_routes)
        // Personal center (no realmId prefix; realm pinned by the bearer
        // token), including the self-service consent endpoints.
        .nest(
            "/api/user",
            user::router()
                .merge(users::router())
                .merge(herald_api_points::routes::user_points_router())
                .merge(herald_api_billing::routes::billing_user_routes())
                .merge(herald_api_auth::user_passkey::router())
                .merge(herald_api_auth::user_phone::router())
                .merge(herald_api_auth::reauth_router())
                .route(
                    "/portal/apps",
                    get(herald_api_auth::user_portal::list_portal_apps),
                )
                .route("/consent/status", get(legal::get_consent_status))
                .route("/consent", post(legal::record_consent))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Realm is session-derived; no {realmId} path parameter.
        .nest(
            "/api/users",
            admin::admin_users::router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .nest(
            "/api/realms",
            realm_routes
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Admin legal management behind the static `/api/legal/admin` segment
        // (public reads have their own static segment); permission enforced
        // in-handler via `require_permission`.
        .nest(
            "/api/legal/admin",
            Router::new()
                .route("/agreements", get(legal::admin_list_agreements))
                .route(
                    "/agreements/versions/{versionId}",
                    get(legal::admin_get_version),
                )
                .route(
                    "/agreements/{agreementType}",
                    axum::routing::put(legal::admin_publish_custom),
                )
                .route(
                    "/agreements/{agreementType}/custom",
                    axum::routing::delete(legal::admin_revert_to_default),
                )
                // Draft lifecycle; the admin UI publishes only via /publish.
                .route(
                    "/agreements/{agreementType}/draft",
                    get(legal::admin_get_draft)
                        .put(legal::admin_save_draft)
                        .delete(legal::admin_discard_draft),
                )
                .route(
                    "/agreements/{agreementType}/publish",
                    axum::routing::post(legal::admin_publish_from_draft),
                )
                .route(
                    "/settings",
                    get(legal::admin_get_legal_settings).put(legal::admin_update_legal_settings),
                )
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Audit log query routes — realm is session-derived
        .nest(
            "/api/audit",
            audit_routes
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Dashboard statistics routes — realm is session-derived
        .nest(
            "/api/dashboard",
            dashboard::dashboard_router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .merge(billing::billing_public_routes())
        .merge(internal_routes_if_configured())
        .merge(
            billing_browser_routes
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        .merge(
            billing_routes
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state((*state).clone(), inject_token_identity)),
        )
        // Flexible auth then the admin-console gate: only first-party Bearer
        // tokens reach these handlers; third-party keys use /api/ext/points/*.
        .nest(
            "/api/points",
            routes::points_router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state(
                    (*state).clone(),
                    crate::application::http::points::auth_middleware::flexible_auth_middleware,
                )),
        )
        .nest("/api/ext", super::ext::create_router((*state).clone()))
        // RFC 9728 / RFC 8414 metadata (path-style issuer
        // /api/oauth/{realmId}); public with per-IP rate limiting; static
        // segments win over the {provider} routes above.
        .route(
            "/.well-known/oauth-protected-resource/mcp/{realmId}",
            get(oauth::mcp_protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server/api/oauth/{realmId}",
            get(oauth::oauth_authorization_server_metadata),
        )
        // MCP protocol endpoint (not a REST resource): no OpenAPI, own OAuth
        // resource-server middleware; merged so the middleware sees the full
        // /mcp/{realmId} path and the outer layers still apply.
        .merge(super::mcp::create_mcp_router((*state).clone()))
        .merge(enterprise_identity_routes_if_enabled((*state).clone()));

    router.merge(billing_test_routes)
}

fn enterprise_identity_routes_if_enabled(state: AppState) -> Router<AppState> {
    use axum::middleware::from_fn_with_state;

    if !state.enterprise_identity_enabled {
        return Router::new();
    }

    Router::new()
        .nest(
            "/api/admin/enterprise-identity",
            herald_api_admin::enterprise_identity::router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state(state, inject_token_identity)),
        )
        .nest(
            "/api/auth/enterprise",
            herald_api_auth::enterprise_pending::router(),
        )
        .nest("/api/auth/saml", herald_api_auth::saml_login::router())
        .nest(
            "/api/auth/org-ldap",
            herald_api_auth::org_ldap_login::router(),
        )
        .nest(
            "/scim/v2/{realmId}/{orgId}",
            herald_api_auth::scim::router(),
        )
}

/// Health check endpoint for monitoring and orchestration
///
/// Used by:
/// - Kubernetes liveness probes (is the service running?)
/// - Kubernetes readiness probes (can the service handle traffic?)
/// - Monitoring systems (Prometheus, Datadog, etc.)
/// - Load balancers (health checks)
///
/// # Health Criteria
///
/// The service is considered **healthy** when:
/// - PostgreSQL database is reachable (`SELECT 1` succeeds)
/// - Redis cache is reachable (PING succeeds)
///
/// # Response Codes
///
/// - **200 OK**: Service is healthy
/// - **503 Service Unavailable**: Service is unhealthy
#[utoipa::path(
    get,
    path = "/health",
    tag = "system",
    responses(
        (status = 200, description = "Service is healthy", body = HealthCheckResponse),
        (status = 503, description = "Service is unhealthy", body = HealthCheckResponse)
    )
)]
async fn health_check(State(state): State<Arc<AppState>>) -> Json<HealthCheckResponse> {
    let db_healthy = sqlx::query("SELECT 1").fetch_one(&state.pool).await.is_ok();

    let cache_healthy = state.cache.health_check().await.is_ok();

    let status = if db_healthy && cache_healthy {
        "healthy"
    } else {
        "unhealthy"
    };

    let uptime = state.startup_time.elapsed().as_secs();

    let version = env!("CARGO_PKG_VERSION");

    let timestamp = chrono::Utc::now().to_rfc3339();

    Json(HealthCheckResponse {
        status: status.to_string(),
        database: db_healthy,
        redis: cache_healthy,
        version: version.to_string(),
        uptime,
        timestamp,
    })
}
