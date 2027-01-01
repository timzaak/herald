use herald_domain::webhook_outbound::{SafeDnsResolver, is_public_ip};
use reqwest::{Client, Method, Url};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

pub fn endpoint(raw: &str, local: bool) -> Option<Url> {
    let mut u = Url::parse(raw).ok()?;
    if !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return None;
    }
    let host = u.host_str()?;
    let ip = host
        .trim_matches(['[', ']'])
        .parse::<std::net::IpAddr>()
        .ok();
    let loopback = local && (host == "localhost" || ip.is_some_and(|ip| ip.is_loopback()));
    if !loopback
        && (u.scheme() != "https" || ip.is_some_and(|ip| !is_public_ip(ip)) || host == "localhost")
    {
        return None;
    }
    if !matches!(u.scheme(), "https" | "http") {
        return None;
    }
    u.path_segments_mut().ok()?.pop_if_empty();
    Some(u)
}
pub struct ScimClient {
    client: Client,
    users: Url,
    token: String,
}
#[derive(Debug)]
pub struct Failure {
    pub status: u16,
    pub unknown: bool,
}
impl Failure {
    pub fn invalid() -> Self {
        Self {
            status: 400,
            unknown: false,
        }
    }
}
impl ScimClient {
    pub fn new(base: &str, token: String, local: bool) -> Result<Self, Failure> {
        let mut users = endpoint(base, local).ok_or_else(Failure::invalid)?;
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .dns_resolver(Arc::new(SafeDnsResolver));
        if local && users.host_str() == Some("localhost") {
            builder = builder.resolve("localhost", std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        }
        users
            .path_segments_mut()
            .map_err(|_| Failure::invalid())?
            .pop_if_empty()
            .push("Users");
        Ok(Self {
            client: builder.build().map_err(|_| Failure::invalid())?,
            users,
            token,
        })
    }
    async fn request(
        &self,
        method: Method,
        url: Url,
        body: Option<Value>,
    ) -> Result<Value, Failure> {
        let write = body.is_some();
        let mut req = self
            .client
            .request(method, url)
            .bearer_auth(&self.token)
            .header("Accept", "application/scim+json, application/json");
        if let Some(v) = body {
            req = req
                .header("Content-Type", "application/scim+json")
                .body(v.to_string());
        }
        let failure = || Failure {
            status: 0,
            unknown: write,
        };
        let mut res = req.send().await.map_err(|_| failure())?;
        if !res.status().is_success() {
            return Err(Failure {
                status: res.status().as_u16(),
                unknown: write && res.status().is_server_error(),
            });
        }
        if res.status().as_u16() == 204 {
            return Ok(Value::Null);
        }
        let mut bytes = vec![];
        while let Some(chunk) = res.chunk().await.map_err(|_| failure())? {
            if bytes.len().saturating_add(chunk.len()) > 1048576 {
                return Err(failure());
            }
            bytes.extend(chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| failure())
    }
    pub async fn find(&self, field: &str, value: &str) -> Result<Option<Value>, Failure> {
        let mut url = self.users.clone();
        url.query_pairs_mut()
            .append_pair("filter", &format!("{field} eq {}", json!(value)));
        let result = self.request(Method::GET, url, None).await?;
        // RFC 7644 §3.4.2: Resources may be omitted when totalResults is zero — only a
        // present-but-non-array value is malformed. A missing key is an empty result set.
        let rows = match result.get("Resources") {
            None | Some(Value::Null) => Vec::new(),
            Some(v) => v.as_array().cloned().ok_or_else(Failure::invalid)?,
        };
        if rows.len() > 1
            || result
                .get("totalResults")
                .and_then(Value::as_u64)
                .is_some_and(|n| n != rows.len() as u64)
        {
            return Err(Failure::invalid());
        }
        if let Some(row) = rows.first()
            && !row[field].as_str().is_some_and(|s| {
                s == value || (field == "userName" && s.eq_ignore_ascii_case(value))
            })
        {
            return Err(Failure::invalid());
        }
        Ok(rows.first().cloned())
    }
    fn resource(&self, id: &str) -> Result<Url, Failure> {
        if matches!(id, "" | "." | "..") {
            return Err(Failure::invalid());
        }
        let mut url = self.users.clone();
        url.path_segments_mut()
            .map_err(|_| Failure::invalid())?
            .push(id);
        Ok(url)
    }
    pub async fn get(&self, id: &str) -> Result<Value, Failure> {
        let user = self.request(Method::GET, self.resource(id)?, None).await?;
        if user.get("id").and_then(Value::as_str) != Some(id) {
            return Err(Failure::invalid());
        }
        Ok(user)
    }
    pub async fn create(
        &self,
        external: &str,
        email: &str,
        name: Option<&str>,
    ) -> Result<Value, Failure> {
        self.request(
            Method::POST,
            self.users.clone(),
            Some(json!({
                "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
                "externalId": external,
                "userName": email,
                "active": true,
                "emails": [{"value": email, "primary": true}],
                "displayName": name.unwrap_or(email)
            })),
        )
        .await
    }
    pub async fn patch_active(
        &self,
        id: &str,
        external: &str,
        active: bool,
    ) -> Result<Value, Failure> {
        let url = self.resource(id)?;
        let patch = json!({"schemas":["urn:ietf:params:scim:api:messages:2.0:PatchOp"],"Operations":[{"op":"replace","value":{"active":active,"externalId":external}}]});
        self.request(Method::PATCH, url, Some(patch)).await
    }

    pub async fn replace(&self, id: &str, user: Value) -> Result<Value, Failure> {
        self.request(Method::PUT, self.resource(id)?, Some(user))
            .await
    }
}

#[test]
fn identity_center_scim_restricts_loopback_exception_to_local_servers() {
    for url in ["https://[::1]", "http://127.0.0.1", "http://localhost:8090"] {
        assert!(endpoint(url, false).is_none());
        assert!(endpoint(url, true).is_some());
    }
    for url in [
        "https://10.1.2.3",
        "https://169.254.169.254",
        "http://example.com",
        "https://secret@host.example",
        "https://example.com/?key=value",
    ] {
        assert!(endpoint(url, true).is_none());
    }
    assert!(endpoint("https://example.com/scim/v2", false).is_some());
}
