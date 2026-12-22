// User Stories: US-MSA-001 ~ US-MSA-004

#![allow(dead_code)]

use crate::tests::schema_test_context::SchemaTestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use herald_core::domain::client::cimd::{CimdFetchError, ClientMetadataDocument};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use tower::ServiceExt;

use crate::tests::helpers::oauth_pkce_helpers::{
    compute_code_challenge, extract_auth_code_from_redirect, generate_code_verifier, generate_state,
};

/// An https callback on a domain Herald never contacts (stub target only).
pub const EXTERNAL_REDIRECT_URI: &str = "https://client-app.example/oauth/callback";

pub fn notes_resource() -> String {
    "https://notes.example.com/mcp".to_string()
}

pub fn calendar_resource() -> String {
    "https://calendar.example.com/mcp".to_string()
}

pub async fn seed_external_resource(
    ctx: &SchemaTestContext,
    resource_uri: &str,
    display_name: &str,
    scopes: &[&str],
    enabled: bool,
) -> uuid::Uuid {
    let id = uuid::Uuid::now_v7();
    let scopes_json = serde_json::json!(scopes).to_string();
    sqlx::query(
        "INSERT INTO external_mcp_resource
            (id, realm_id, resource_uri, display_name, scopes, enabled, generation)
         VALUES ($1, $2, $3, $4, $5::jsonb, $6, 0)",
    )
    .bind(id)
    .bind(&ctx._realm_id)
    .bind(resource_uri)
    .bind(display_name)
    .bind(&scopes_json)
    .bind(enabled)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to seed external MCP resource");
    id
}

/// Toggle through the production repo call — a raw UPDATE here would skip
/// the generation bump/drift the kill-switch scenarios assert.
pub async fn set_entry_enabled(ctx: &SchemaTestContext, id: uuid::Uuid, enabled: bool) {
    ctx._app_state
        .external_mcp_resource_repo
        .update_enabled_with_generation(&ctx._realm_id, id, enabled)
        .await
        .expect("failed to toggle external MCP resource");
}

pub async fn set_entry_scopes(ctx: &SchemaTestContext, id: uuid::Uuid, scopes: &[&str]) {
    let scopes_json = serde_json::json!(scopes).to_string();
    sqlx::query(
        "UPDATE external_mcp_resource SET scopes = $2::jsonb, updated_at = NOW() WHERE id = $1",
    )
    .bind(id)
    .bind(&scopes_json)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to set external MCP resource scopes");
}

pub async fn entry_generation(ctx: &SchemaTestContext, id: uuid::Uuid) -> i64 {
    sqlx::query_scalar("SELECT generation FROM external_mcp_resource WHERE id = $1")
        .bind(id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("entry must exist")
}

/// Map-backed CIMD fetcher stub; counts fetches so cache scenarios can
/// assert no second call-out.
pub struct MapCimdFetcher {
    documents: HashMap<String, ClientMetadataDocument>,
    failures: HashMap<String, CimdFetchError>,
    pub calls: Mutex<usize>,
}

impl MapCimdFetcher {
    pub fn new() -> Self {
        Self {
            documents: HashMap::new(),
            failures: HashMap::new(),
            calls: Mutex::new(0),
        }
    }

    pub fn with_document(mut self, client_id: &str, document: ClientMetadataDocument) -> Self {
        self.documents.insert(client_id.to_string(), document);
        self
    }

    pub fn with_failure(mut self, client_id: &str, error: CimdFetchError) -> Self {
        self.failures.insert(client_id.to_string(), error);
        self
    }

    pub fn call_count(&self) -> usize {
        *self.calls.lock().expect("counter lock")
    }
}

impl herald_core::domain::client::cimd::CimdMetadataFetcher for MapCimdFetcher {
    fn fetch<'a>(
        &'a self,
        client_id: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<ClientMetadataDocument, CimdFetchError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            *self.calls.lock().expect("counter lock") += 1;
            if let Some(document) = self.documents.get(client_id) {
                return Ok(document.clone());
            }
            if let Some(error) = self.failures.get(client_id) {
                return Err(error.clone());
            }
            Err(CimdFetchError::Network)
        })
    }
}

pub fn cimd_document(
    client_id: &str,
    redirect_uris: &[&str],
    client_name: Option<&str>,
) -> ClientMetadataDocument {
    ClientMetadataDocument {
        client_id: client_id.to_string(),
        client_name: client_name.map(str::to_string),
        redirect_uris: redirect_uris.iter().map(|uri| uri.to_string()).collect(),
        cache_max_age: None,
    }
}

pub async fn spawn_document_server(
    body: String,
    status: u16,
    content_type: &str,
) -> (String, tokio::task::JoinHandle<()>) {
    let content_type = content_type.to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.expect("accept one request");
        let mut connection = socket;
        // Scenarios pull each fresh server once; positive caching keeps the
        // fetcher out on later calls.
        let mut buffer = [0u8; 2048];
        let _ = tokio::io::AsyncReadExt::read(&mut connection, &mut buffer).await;
        let response = format!(
            "HTTP/1.1 {status} OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        use tokio::io::AsyncWriteExt;
        let _ = connection.write_all(response.as_bytes()).await;
        let _ = connection.shutdown().await;
    });
    (format!("http://{addr}"), handle)
}

/// GETs a fixed base URL and parses whatever comes back — validation and
/// egress filtering stay in the real adapter; this stub exists to drive the
/// api-oauth orchestration with real HTTP bytes.
pub struct HttpBackedCimdFetcher {
    base_url: String,
}

impl HttpBackedCimdFetcher {
    pub fn new(base_url: String) -> Self {
        Self { base_url }
    }
}

impl herald_core::domain::client::cimd::CimdMetadataFetcher for HttpBackedCimdFetcher {
    fn fetch<'a>(
        &'a self,
        client_id: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<ClientMetadataDocument, CimdFetchError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let response = reqwest::get(&self.base_url)
                .await
                .map_err(|_| CimdFetchError::Network)?;
            if !response.status().is_success() {
                return Err(CimdFetchError::HttpStatus(response.status().as_u16()));
            }
            let document: serde_json::Value = response
                .json()
                .await
                .map_err(|_| CimdFetchError::InvalidDocument("body is not valid JSON"))?;
            let declared =
                document["client_id"]
                    .as_str()
                    .ok_or(CimdFetchError::InvalidDocument(
                        "client_id must be a string",
                    ))?;
            if declared != client_id {
                return Err(CimdFetchError::InvalidDocument(
                    "document client_id does not match the fetch URL",
                ));
            }
            let redirect_uris = document["redirect_uris"]
                .as_array()
                .ok_or(CimdFetchError::InvalidDocument(
                    "redirect_uris must be a non-empty array",
                ))?
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_string)
                        .ok_or(CimdFetchError::InvalidDocument(
                            "redirect_uris entries must be strings",
                        ))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let client_name = document["client_name"].as_str().map(str::to_string);
            Ok(ClientMetadataDocument {
                client_id: declared.to_string(),
                client_name,
                redirect_uris,
                cache_max_age: None,
            })
        })
    }
}

/// Private-override pattern (`google_jwks_url` precedent): the shared
/// SchemaTestContext stays untouched, safe under parallel nextest.
pub fn router_with_cimd(
    ctx: &SchemaTestContext,
    fetcher: std::sync::Arc<dyn herald_core::domain::client::cimd::CimdMetadataFetcher>,
) -> axum::Router {
    ctx.create_unified_test_router_with_state(|state| {
        state.cimd_metadata_fetcher = fetcher;
    })
}

/// Authorize as a CIMD client for an external resource. `ip` feeds the
/// per-IP rate-limit keys — pass a scenario-unique address so parallel
/// tests never share a Redis budget (CIMD keys are not schema-scoped).
#[allow(clippy::too_many_arguments)]
pub async fn cimd_authorize_external(
    app: &axum::Router,
    realm_id: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    resource: &str,
    scope: Option<&str>,
    ip: &str,
) -> axum::response::Response {
    let mut query = format!(
        "/api/oauth/{realm_id}/authorize?client_id={client_id}&redirect_uri={redirect_uri}&state={state}&response_type=code&code_challenge={code_challenge}&code_challenge_method=S256&resource={resource}",
        client_id = urlencoding::encode(client_id),
        redirect_uri = urlencoding::encode(redirect_uri),
        state = urlencoding::encode(state),
        code_challenge = urlencoding::encode(code_challenge),
        resource = urlencoding::encode(resource),
    );
    if let Some(scope) = scope {
        query.push_str(&format!("&scope={}", urlencoding::encode(scope)));
    }
    app.clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(&query)
                .header("x-forwarded-for", ip)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

/// GET the consent probe on an explicit router: CIMD probes must run
/// against the stub-fetched AppState.
pub async fn consent_probe_on(
    app: &axum::Router,
    realm_id: &str,
    token: &str,
    oauth_client_id: &str,
    redirect_uri: &str,
    state: &str,
) -> axum::response::Response {
    let uri = format!(
        "/api/oauth/{}/consent?oauth_client_id={}&redirect_uri={}&state={}",
        realm_id,
        urlencoding::encode(oauth_client_id),
        urlencoding::encode(redirect_uri),
        urlencoding::encode(state),
    );
    app.clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

pub async fn consent_decision_on(
    app: &axum::Router,
    realm_id: &str,
    token: &str,
    oauth_client_id: &str,
    redirect_uri: &str,
    state: &str,
    approved: bool,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/oauth/{realm_id}/consent"))
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", token))
                .body(Body::from(
                    json!({
                        "oauth_client_id": oauth_client_id,
                        "redirect_uri": redirect_uri,
                        "state": state,
                        "approved": approved,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
}

pub async fn exchange_external_code(
    app: &axum::Router,
    realm_id: &str,
    code: &str,
    redirect_uri: &str,
    client_id: &str,
    code_verifier: &str,
    resource: &str,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/oauth/{realm_id}/token"))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "3.3.3.3")
                .body(Body::from(
                    json!({
                        "grant_type": "authorization_code",
                        "code": code,
                        "redirect_uri": redirect_uri,
                        "client_id": client_id,
                        "code_verifier": code_verifier,
                        "resource": resource,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
}

/// Full CIMD external chain: authorize → consent probe → approve → exchange.
/// The user must already hold a session: a password login with OAuth
/// context completes the flow (GETDEL + direct mint), leaving nothing for
/// the probe to read.
#[allow(clippy::too_many_arguments)]
pub async fn obtain_external_cimd_tokens(
    ctx: &SchemaTestContext,
    fetcher: std::sync::Arc<MapCimdFetcher>,
    realm_id: &str,
    client_id: &str,
    redirect_uri: &str,
    resource: &str,
    scope: Option<&str>,
    session_token: &str,
) -> Value {
    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let app = router_with_cimd(ctx, fetcher.clone());
    let authorize_response = cimd_authorize_external(
        &app,
        realm_id,
        client_id,
        redirect_uri,
        &state,
        &code_challenge,
        resource,
        scope,
        "3.3.3.3",
    )
    .await;
    assert_eq!(
        authorize_response.status(),
        StatusCode::FOUND,
        "CIMD authorize for a whitelisted resource must redirect to the consent page"
    );
    let location = authorize_response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .expect("authorize Location header")
        .to_string();
    assert!(
        location.starts_with(&format!("/{realm_id}/auth/consent?")),
        "CIMD authorize must land on the consent page, got: {location}"
    );

    let probe = consent_probe_on(
        &app,
        realm_id,
        session_token,
        client_id,
        redirect_uri,
        &state,
    )
    .await;
    assert_eq!(probe.status(), StatusCode::OK, "probe must succeed");
    let probe_body: Value = crate::tests::response_json(probe).await;
    // Either an ask or remembered-grant silence is valid here (repeat
    // authorizations inside one test); the ask/silent split is asserted by
    // the consent-memory scenario.
    assert!(
        probe_body["consent_required"].as_bool().is_some(),
        "the probe must report the consent flag, got: {probe_body}"
    );
    assert_eq!(probe_body["clientKind"].as_str(), Some("cimd"));

    let decision = consent_decision_on(
        &app,
        realm_id,
        session_token,
        client_id,
        redirect_uri,
        &state,
        true,
    )
    .await;
    assert_eq!(decision.status(), StatusCode::OK, "decision must succeed");
    let decision_body: Value = crate::tests::response_json(decision).await;
    assert_eq!(decision_body["status"].as_str(), Some("authorized"));
    let redirect_to = decision_body["redirect_to"]
        .as_str()
        .expect("approval must carry redirect_to")
        .to_string();
    let code = extract_auth_code_from_redirect(&redirect_to)
        .expect("approval redirect must carry the code");

    let token_response = exchange_external_code(
        &app,
        realm_id,
        &code,
        redirect_uri,
        client_id,
        &code_verifier,
        resource,
    )
    .await;
    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "the external exchange must succeed"
    );
    let token_json: Value = crate::tests::response_json(token_response).await;
    assert!(
        token_json.get("id_token").is_none(),
        "the external grant never issues an id_token"
    );
    token_json
}

/// Registered-client variant of the full external chain; the user must
/// already hold a session (an in-flow login would consume the state).
pub async fn obtain_external_tokens_for_registered_client(
    ctx: &SchemaTestContext,
    realm_id: &str,
    client_id: &str,
    redirect_uri: &str,
    resource: &str,
    scope: Option<&str>,
    session_token: &str,
) -> Value {
    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let app = ctx.create_unified_test_router();
    let authorize_response = cimd_authorize_external(
        &app,
        realm_id,
        client_id,
        redirect_uri,
        &state,
        &code_challenge,
        resource,
        scope,
        "3.3.3.3",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);
    let decision = consent_decision_on(
        &app,
        realm_id,
        session_token,
        client_id,
        redirect_uri,
        &state,
        true,
    )
    .await;
    assert_eq!(decision.status(), StatusCode::OK);
    let decision_body: Value = crate::tests::response_json(decision).await;
    let redirect_to = decision_body["redirect_to"].as_str().expect("redirect_to");
    let code = extract_auth_code_from_redirect(redirect_to).expect("code");

    let token_response = exchange_external_code(
        &app,
        realm_id,
        &code,
        redirect_uri,
        client_id,
        &code_verifier,
        resource,
    )
    .await;
    assert_eq!(token_response.status(), StatusCode::OK);
    crate::tests::response_json(token_response).await
}

pub async fn mcp_resources_admin_request(
    ctx: &SchemaTestContext,
    token: &str,
    method: &str,
    uri: &str,
    body: Option<String>,
) -> axum::response::Response {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", token));
    let request = match body {
        Some(body) => builder.body(Body::from(body)).unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    ctx.create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap()
}

/// Decode a JWT without verifying it — signature checks live in the JWKS
/// and rotation scenarios.
pub fn jwt_parts(token: &str) -> (Value, Value) {
    use base64::Engine;
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let mut segments = token.split('.');
    let header_raw = segments.next().expect("jwt header segment");
    let payload_raw = segments.next().expect("jwt payload segment");
    let header: Value =
        serde_json::from_slice(&engine.decode(header_raw).expect("header must be base64url"))
            .expect("header must be JSON");
    let payload: Value = serde_json::from_slice(
        &engine
            .decode(payload_raw)
            .expect("payload must be base64url"),
    )
    .expect("payload must be JSON");
    (header, payload)
}

pub async fn count_audit_actions(ctx: &SchemaTestContext, action: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM audit_events WHERE realm_id = $1 AND action = $2")
        .bind(&ctx._realm_id)
        .bind(action)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap()
}
