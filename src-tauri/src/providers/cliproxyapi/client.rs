//! CLIProxyAPI's management API (v8): its credentials, and requests relayed as one of them
//! (`/requests/api-call`, which puts the credential's token where a header says `$TOKEN$`).

use std::{collections::HashMap, time::Duration};

use reqwest::{blocking::Client, StatusCode, Url};
use serde_json::{json, Value};
use thiserror::Error;

use crate::providers::{
    relay::{UpstreamRequest, UpstreamResponse},
    upstream_accounts::Upstream,
    ProviderError,
};

/// The management API under a CLIProxyAPI address.
const MANAGEMENT_PATH: &str = "/v8/management";

/// What a user may type for a CLIProxyAPI address: its root, a management API's root, or one of
/// its gateways. All share one port.
const ADDRESS_SUFFIXES: &[&str] = &["/v8/management", "/v0/management", "/v1beta", "/v1"];

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum CliProxyApiError {
    #[error("Configure the CLIProxyAPI server in Customize.")]
    MissingConfig,
    #[error("Enter a valid CLIProxyAPI address, such as http://127.0.0.1:8317.")]
    InvalidAddress,
    #[error("Enter the CLIProxyAPI management key.")]
    MissingKey,
    #[error("This CLIProxyAPI server is already added with the same management key.")]
    Duplicate,
    #[error("The CLIProxyAPI connection could not be read or updated securely.")]
    CredentialStorage,
    #[error(
        "CLIProxyAPI's management API is off. Set remote-management.secret-key, allow remote \
         management when OpenQuota runs on another machine, and restart CLIProxyAPI."
    )]
    ManagementUnavailable,
    #[error("CLIProxyAPI refused the management key.")]
    KeyRefused,
    #[error("CLIProxyAPI is rate limiting requests. Try again later.")]
    RateLimited,
    #[error("CLIProxyAPI request failed (HTTP {0}).")]
    RequestFailed(u16),
    #[error("Could not reach CLIProxyAPI. Check the server address and connection.")]
    ConnectionFailed,
    #[error("CLIProxyAPI returned an invalid response.")]
    InvalidResponse,
}

impl From<CliProxyApiError> for ProviderError {
    fn from(error: CliProxyApiError) -> Self {
        use crate::models::ProviderErrorKind as Kind;

        let kind = match error {
            CliProxyApiError::MissingConfig
            | CliProxyApiError::MissingKey
            | CliProxyApiError::KeyRefused => Kind::Authentication,
            CliProxyApiError::ManagementUnavailable => Kind::Permission,
            CliProxyApiError::CredentialStorage => Kind::CredentialStorage,
            CliProxyApiError::RateLimited => Kind::RateLimited,
            CliProxyApiError::RequestFailed(_) | CliProxyApiError::ConnectionFailed => {
                Kind::Network
            }
            CliProxyApiError::InvalidAddress | CliProxyApiError::Duplicate => Kind::Internal,
            CliProxyApiError::InvalidResponse => Kind::InvalidResponse,
        };
        ProviderError::from_display(kind, error)
    }
}

/// The root of a CLIProxyAPI address, without a trailing slash: the server root that its
/// management API and gateways sit under.
pub(crate) fn server_root(value: &str) -> Result<String, CliProxyApiError> {
    let mut url = Url::parse(value.trim()).map_err(|_| CliProxyApiError::InvalidAddress)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(CliProxyApiError::InvalidAddress);
    }
    url.set_query(None);
    url.set_fragment(None);
    let mut path = url.path().trim_end_matches('/').to_owned();
    if let Some(stripped) = ADDRESS_SUFFIXES
        .iter()
        .find_map(|suffix| path.strip_suffix(suffix))
    {
        path = stripped.to_owned();
    }
    url.set_path(if path.is_empty() { "/" } else { &path });
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// The CLIProxyAPI provider whose credentials an upstream's card shows.
fn credential_provider(upstream: Upstream) -> &'static str {
    match upstream {
        Upstream::Codex => "codex",
        Upstream::Claude => "claude",
        Upstream::Antigravity => "antigravity",
        Upstream::Grok => "xai",
    }
}

/// One enabled credential of an upstream, as CLIProxyAPI lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Credential {
    /// CLIProxyAPI's handle for the credential.
    pub(crate) auth_index: String,
    pub(crate) name: String,
    /// Codex's ChatGPT account, which its usage request names.
    pub(crate) chatgpt_account_id: Option<String>,
    pub(crate) plan: Option<String>,
    /// Why CLIProxyAPI cannot use the credential now: a cooldown or a refusal.
    pub(crate) status_message: Option<String>,
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// The credential as listed; none for another provider's, a disabled one, or one without an
/// index.
fn listed(upstream: Upstream, item: &Value) -> Option<Credential> {
    let kind = text(&item["provider"]).or_else(|| text(&item["type"]))?;
    if !kind.eq_ignore_ascii_case(credential_provider(upstream))
        || item["disabled"] == true
        || text(&item["status"]).is_some_and(|status| status.eq_ignore_ascii_case("disabled"))
    {
        return None;
    }
    let auth_index = text(&item["auth_index"])?;
    let email = text(&item["email"])
        .or_else(|| text(&item["account"]).filter(|account| account.contains('@')));
    let name = text(&item["label"])
        .or_else(|| email.clone())
        .or_else(|| text(&item["name"]).map(|name| name.trim_end_matches(".json").to_owned()))
        .unwrap_or_else(|| auth_index.clone());
    let unusable = item["unavailable"] == true
        || text(&item["status"]).is_some_and(|status| status.eq_ignore_ascii_case("error"));
    Some(Credential {
        auth_index,
        name,
        chatgpt_account_id: text(&item["id_token"]["chatgpt_account_id"]),
        plan: text(&item["id_token"]["plan_type"]),
        status_message: text(&item["status_message"]).filter(|_| unusable),
    })
}

pub(crate) struct ManagementClient {
    client: Client,
    management: String,
    key: zeroize::Zeroizing<String>,
}

impl ManagementClient {
    pub(crate) fn new(
        http: &crate::http_client::ProviderClient,
        root: &str,
        key: &str,
    ) -> Result<Self, CliProxyApiError> {
        let client = http.current().map_err(|_| {
            crate::app_warn!("http", "CLIProxyAPI client setup failed");
            CliProxyApiError::ConnectionFailed
        })?;
        Ok(Self {
            client,
            management: format!("{}{MANAGEMENT_PATH}", root.trim_end_matches('/')),
            key: zeroize::Zeroizing::new(key.to_owned()),
        })
    }

    /// The HTTP client every CLIProxyAPI request of a server uses.
    pub(crate) fn http(provider_id: &str) -> Result<crate::http_client::ProviderClient, String> {
        crate::http_client::ProviderClient::new(provider_id, |builder| {
            builder
                .gzip(true)
                .connect_timeout(Duration::from_secs(8))
                // A relayed request waits for the upstream's answer too.
                .timeout(Duration::from_secs(30))
                .user_agent(concat!("OpenQuota/", env!("CARGO_PKG_VERSION")))
        })
        .map_err(|_| "client setup".to_owned())
    }

    /// A management API request with the key, and its JSON answer.
    fn request(
        &self,
        stage: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, CliProxyApiError> {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.management))
            .bearer_auth(self.key.as_str())
            .header("Accept", "application/json");
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().map_err(|error| {
            let reason = if error.is_timeout() {
                "timeout"
            } else if error.is_connect() {
                "connect"
            } else {
                "transport"
            };
            crate::app_warn!("http", "CLIProxyAPI {stage} request failed ({reason})");
            CliProxyApiError::ConnectionFailed
        })?;
        let status = response.status();
        // Never log the body: relayed answers carry account data.
        let body: Value = response
            .bytes()
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null);
        if !status.is_success() {
            crate::app_warn!("http", "CLIProxyAPI {stage} HTTP {}", status.as_u16());
            return Err(refusal(status, &body));
        }
        if body.is_null() {
            return Err(CliProxyApiError::InvalidResponse);
        }
        Ok(body)
    }

    /// The upstream's enabled credentials.
    pub(crate) fn credentials(
        &self,
        upstream: Upstream,
    ) -> Result<Vec<Credential>, CliProxyApiError> {
        let listing = self.request(
            "credential list",
            reqwest::Method::GET,
            "/credentials",
            None,
        )?;
        let files = listing["files"]
            .as_array()
            .ok_or(CliProxyApiError::InvalidResponse)?;
        let mut credentials: Vec<Credential> = Vec::new();
        for credential in files.iter().filter_map(|item| listed(upstream, item)) {
            if !credentials
                .iter()
                .any(|known| known.auth_index == credential.auth_index)
            {
                credentials.push(credential);
            }
        }
        Ok(credentials)
    }

    /// Sends `request` as the credential: CLIProxyAPI puts its token where a header says
    /// `$TOKEN$`, and sends it through the credential's own proxy.
    pub(crate) fn relay(
        &self,
        auth_index: &str,
        request: &UpstreamRequest,
    ) -> Result<UpstreamResponse, String> {
        let header: serde_json::Map<String, Value> = request
            .headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), Value::from(value.as_str())))
            .collect();
        let mut call = json!({
            "auth_index": auth_index,
            "method": request.method,
            "url": request.url,
            "header": header,
        });
        if let Some(body) = &request.body {
            call["data"] = Value::from(body.as_str());
        }
        let answer = self
            .request(
                "relayed request",
                reqwest::Method::POST,
                "/requests/api-call",
                Some(&call),
            )
            .map_err(|error| error.to_string())?;
        relayed_answer(&answer).ok_or_else(|| CliProxyApiError::InvalidResponse.to_string())
    }
}

/// An `api-call` answer: `{status_code, header: {name: [values]}, body: "<text>"}`.
fn relayed_answer(answer: &Value) -> Option<UpstreamResponse> {
    let status = answer["status_code"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
        .and_then(|status| StatusCode::from_u16(status).ok())?;
    let headers: HashMap<String, String> = answer["header"]
        .as_object()
        .map(|headers| {
            headers
                .iter()
                .filter_map(|(name, values)| {
                    let value = values.get(0).and_then(Value::as_str).or(values.as_str())?;
                    Some((name.to_ascii_lowercase(), value.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    let body = match &answer["body"] {
        Value::String(body) => body.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    Some(UpstreamResponse {
        status,
        headers,
        body,
    })
}

fn refusal(status: StatusCode, body: &Value) -> CliProxyApiError {
    match status {
        // Without a management key, from a remote client without remote management, or in Home
        // mode, the management routes are not served at all.
        StatusCode::NOT_FOUND if body.get("error").is_none() => {
            CliProxyApiError::ManagementUnavailable
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => CliProxyApiError::KeyRefused,
        StatusCode::TOO_MANY_REQUESTS => CliProxyApiError::RateLimited,
        _ => CliProxyApiError::RequestFailed(status.as_u16()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_address_form_names_the_server_root() {
        for typed in [
            "http://127.0.0.1:8317",
            "http://127.0.0.1:8317/",
            "http://127.0.0.1:8317/v8/management",
            "http://127.0.0.1:8317/v0/management/",
            "http://127.0.0.1:8317/v1",
            "http://127.0.0.1:8317/v1beta?x=1#y",
        ] {
            assert_eq!(
                server_root(typed).unwrap(),
                "http://127.0.0.1:8317",
                "{typed}"
            );
        }
        assert_eq!(
            server_root("https://proxy.example.test/cpa/v1").unwrap(),
            "https://proxy.example.test/cpa"
        );
        for invalid in ["", "127.0.0.1:8317", "ftp://host", "http://user:pass@host"] {
            assert_eq!(server_root(invalid), Err(CliProxyApiError::InvalidAddress));
        }
    }

    #[test]
    fn only_the_upstreams_enabled_credentials_are_listed() {
        let items = json!([
            {"provider": "codex", "auth_index": "a", "email": "a@example.test",
             "id_token": {"chatgpt_account_id": "acct", "plan_type": "plus"}},
            {"type": "codex", "auth_index": "b", "name": "b@example.test.json",
             "unavailable": true, "status_message": "cooling down"},
            {"provider": "codex", "auth_index": "c", "disabled": true},
            {"provider": "codex", "auth_index": "d", "status": "disabled"},
            {"provider": "codex"},
            {"provider": "claude", "auth_index": "e"},
            {"provider": "codex", "auth_index": "f", "label": "Work", "status": "error",
             "status_message": "refused"},
            {"provider": "codex", "auth_index": "g", "status_message": "fine"},
        ]);
        let credentials: Vec<_> = items
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| listed(Upstream::Codex, item))
            .collect();
        let names: Vec<_> = credentials.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a@example.test", "b@example.test", "Work", "g"]);
        assert_eq!(credentials[0].chatgpt_account_id.as_deref(), Some("acct"));
        assert_eq!(credentials[0].plan.as_deref(), Some("plus"));
        assert_eq!(
            credentials[1].status_message.as_deref(),
            Some("cooling down")
        );
        assert_eq!(credentials[2].status_message.as_deref(), Some("refused"));
        // A message on a usable credential is not a reason it cannot be used.
        assert_eq!(credentials[3].status_message, None);
        assert!(listed(
            Upstream::Grok,
            &json!({"provider": "xai", "auth_index": "x"})
        )
        .is_some());
    }

    #[test]
    fn management_refusals_are_worded_as_cliproxyapis() {
        assert_eq!(
            refusal(StatusCode::NOT_FOUND, &Value::Null),
            CliProxyApiError::ManagementUnavailable
        );
        assert_eq!(
            refusal(StatusCode::NOT_FOUND, &json!({"error": "no such auth"})),
            CliProxyApiError::RequestFailed(404)
        );
        assert_eq!(
            refusal(StatusCode::UNAUTHORIZED, &Value::Null),
            CliProxyApiError::KeyRefused
        );
        assert_eq!(
            refusal(StatusCode::FORBIDDEN, &Value::Null),
            CliProxyApiError::KeyRefused
        );
        for error in [
            CliProxyApiError::ManagementUnavailable,
            CliProxyApiError::KeyRefused,
            CliProxyApiError::ConnectionFailed,
            CliProxyApiError::Duplicate,
        ] {
            assert!(error.to_string().contains("CLIProxyAPI"), "{error}");
            assert!(!error.to_string().contains("Sub2API"), "{error}");
        }
    }

    #[test]
    fn a_relayed_answer_keeps_its_status_first_header_values_and_body() {
        let answer = relayed_answer(&json!({
            "status_code": 200,
            "header": {"Date": ["Sun, 29 Nov 2026 10:00:00 GMT", "later"], "X-One": "v"},
            "body": "{\"ok\":true}",
        }))
        .unwrap();
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.header("date"), Some("Sun, 29 Nov 2026 10:00:00 GMT"));
        assert_eq!(answer.header("x-one"), Some("v"));
        assert_eq!(answer.json(), json!({"ok": true}));
        assert!(relayed_answer(&json!({"body": ""})).is_none());
    }
}
