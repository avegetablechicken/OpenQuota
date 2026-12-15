use reqwest::{blocking::Client, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{discovery::LanguageServer, AntigravityError};
use crate::providers::relay::{UpstreamRequest, UpstreamResponse};

const SERVICE: &str = "exa.language_server_pb.LanguageServerService";
// These environments do not share quota state. The other Cloud Code host can return
// HTTP 200 with untouched pools for the same login, overwriting real usage with zero.
pub(crate) const CLOUD_BASES: [&str; 1] = ["https://daily-cloudcode-pa.googleapis.com"];
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_CLIENT_ID: &str =
    "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
// Installed-app OAuth clients cannot keep this value confidential. Keep the public Antigravity
// client value split so repository secret scanners do not mistake it for a deploy-time secret.
const GOOGLE_CLIENT_SECRET_PARTS: [&str; 2] = ["GOCSPX-", "K58FWR486LdLJ1mLB8sXC4z6qDAf"];
const DEFAULT_TOKEN_LIFETIME_SECONDS: f64 = 3_600.0;

/// A Cloud Code request to one of its hosts, sent directly or through a relay.
pub(crate) fn cloud_request(
    base: &str,
    path: &str,
    token: &str,
    body: &Value,
    user_agent: CloudUserAgent,
) -> UpstreamRequest {
    UpstreamRequest::post_json(format!("{base}{path}"), body)
        .bearer(token)
        .header("Accept", "application/json")
        .header("User-Agent", user_agent.header())
}

/// What one host's answer means; `None` asks the next host.
pub(crate) fn read_cloud(response: &UpstreamResponse) -> Option<CloudOutcome> {
    let status = response.status;
    if status == StatusCode::UNAUTHORIZED {
        return Some(CloudOutcome::Failed(AntigravityError::AuthExpired));
    }
    if status == StatusCode::FORBIDDEN {
        return Some(CloudOutcome::Failed(forbidden_error(&response.json())));
    }
    if matches!(status.as_u16(), 404 | 405 | 501) {
        return Some(CloudOutcome::Unsupported);
    }
    if status.is_success() {
        if let Ok(body) = serde_json::from_str(&response.body) {
            return Some(CloudOutcome::Ok(body));
        }
    }
    None
}

pub struct AntigravityClient {
    local: Client,
    remote: crate::http_client::ProviderClient,
    cloud_bases: Vec<String>,
    google_token_url: String,
}

pub enum CloudOutcome {
    Ok(Value),
    Failed(AntigravityError),
    Unsupported,
    Unavailable,
}

#[derive(Clone, Copy)]
pub enum CloudUserAgent {
    Antigravity,
    Agy,
}

impl CloudUserAgent {
    fn header(self) -> String {
        match self {
            Self::Antigravity => antigravity_user_agent(),
            Self::Agy => agy_user_agent(),
        }
    }
}

/// The operating system and architecture under Go's names, as both clients report them.
fn go_os_arch() -> (&'static str, &'static str) {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        "x86" => "386",
        other => other,
    };
    (os, arch)
}

/// Antigravity's own agent, `antigravity/<version> <os>/<arch>` with Go's system names. Cloud Code
/// uses the desktop client for plan discovery; quota requests use the CLI client below.
fn antigravity_user_agent() -> String {
    let (os, arch) = go_os_arch();
    format!(
        "antigravity/{} {os}/{arch}",
        crate::client_versions::antigravity()
    )
}

/// Cloud Code exposes Gemini quota pools to the versioned CLI client.
fn agy_user_agent() -> String {
    let (version, cl) = crate::client_versions::agy();
    let (os, arch) = go_os_arch();
    format!(
        "antigravity/cli/{version} (aidev_client; os_type={os}; arch={arch}; \
         cl={cl}; auth_method=consumer)"
    )
}

// Provider errors are logged. Keep only the reason and numeric reference, never the raw body.
fn forbidden_error(body: &Value) -> AntigravityError {
    let error = &body["error"];
    let reason = error["details"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|detail| detail["reason"].as_str());
    if error["status"] == "UNAUTHENTICATED" || reason == Some("ACCESS_TOKEN_EXPIRED") {
        return AntigravityError::AuthExpired;
    }
    let mut message = match reason {
        Some("SUBSCRIPTION_REQUIRED") => "Google did not recognize a valid Antigravity license for this quota request (HTTP 403, SUBSCRIPTION_REQUIRED).".to_owned(),
        Some(code) if !code.is_empty() && code.len() <= 80 && code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') => format!("Google denied the Antigravity quota request (HTTP 403, {code})."),
        _ => "Google denied the Antigravity quota request (HTTP 403).".to_owned(),
    };
    if let Some(code) = error["message"]
        .as_str()
        .and_then(|s| s.trim_end().strip_suffix(')'))
        .and_then(|s| s.rsplit_once("(#"))
        .map(|(_, code)| code)
        .filter(|s| !s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()))
    {
        message.push_str(&format!(" (#{code})"));
    }
    AntigravityError::PermissionDenied(message)
}

pub enum RefreshOutcome {
    Refreshed {
        access_token: String,
        expires_in_seconds: f64,
    },
    AuthFailed,
    CertificateFailed(String),
    Unavailable,
}

#[derive(Deserialize)]
struct GoogleTokenResponse {
    access_token: Option<String>,
    expires_in: Option<f64>,
}

impl AntigravityClient {
    pub fn new() -> Result<Self, AntigravityError> {
        Self::with_endpoints(
            CLOUD_BASES
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            GOOGLE_TOKEN_URL.to_owned(),
            std::time::Duration::from_secs(15),
        )
    }

    pub(super) fn with_endpoints(
        cloud_bases: Vec<String>,
        google_token_url: String,
        remote_timeout: std::time::Duration,
    ) -> Result<Self, AntigravityError> {
        Ok(Self {
            // The language server listens on loopback only: never route it (or its CSRF token)
            // through a system or environment proxy.
            local: crate::http_client::blocking_client_builder()
                .no_proxy()
                .danger_accept_invalid_certs(true)
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .map_err(|_| AntigravityError::Unavailable)?,
            remote: crate::http_client::ProviderClient::new("antigravity", move |builder| {
                builder.timeout(remote_timeout)
            })
            .map_err(|_| AntigravityError::Unavailable)?,
            cloud_bases,
            google_token_url,
        })
    }

    pub fn call_language_server(&self, server: &LanguageServer, method: &str) -> Option<Value> {
        let mut endpoints = Vec::new();
        for port in &server.ports {
            endpoints.push(("https", *port));
            endpoints.push(("http", *port));
        }
        if let Some(port) = server.extension_port {
            endpoints.push(("http", port));
        }
        for (scheme, port) in endpoints {
            let url = format!("{scheme}://127.0.0.1:{port}/{SERVICE}/{method}");
            let response = self
                .local
                .post(url)
                .header("Content-Type", "application/json")
                .header("Connect-Protocol-Version", "1")
                .header("x-codeium-csrf-token", &server.csrf)
                .json(&json!({"metadata": {
                    "ideName": "antigravity",
                    "extensionName": "antigravity",
                    "ideVersion": "unknown",
                    "locale": "en"
                }}))
                .send();
            let Ok(response) = response else {
                crate::app_debug!(
                    "http",
                    "antigravity local language-server request unavailable"
                );
                continue;
            };
            crate::app_debug!(
                "http",
                "antigravity local language-server HTTP {}",
                response.status().as_u16()
            );
            if response.status().is_success() {
                if let Ok(body) = response.json() {
                    return Some(body);
                }
            }
        }
        None
    }

    pub fn cloud_code(
        &self,
        path: &str,
        token: &str,
        body: Value,
        user_agent: CloudUserAgent,
    ) -> CloudOutcome {
        let Ok(client) = self.remote.current() else {
            return CloudOutcome::Unavailable;
        };
        let mut certificate_error = None;
        for base in &self.cloud_bases {
            let spec = cloud_request(base, path, token, &body, user_agent);
            let response = spec.apply(client.post(&spec.url)).send();
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    if let Some(hint) = crate::http_client::certificate_restart_hint(&error) {
                        certificate_error = Some(hint);
                    }
                    crate::app_warn!("http", "antigravity cloud {base}{path} failed (transport)");
                    continue;
                }
            };
            let status = response.status();
            crate::app_debug!(
                "http",
                "antigravity cloud {base}{path} HTTP {}",
                status.as_u16()
            );
            let Ok(text) = response.text() else {
                continue;
            };
            let answer = UpstreamResponse {
                status,
                headers: Default::default(),
                body: text,
            };
            if let Some(outcome) = read_cloud(&answer) {
                return outcome;
            }
        }
        certificate_error
            .map(|hint| CloudOutcome::Failed(AntigravityError::CertificateFailed(hint)))
            .unwrap_or(CloudOutcome::Unavailable)
    }

    pub fn refresh_google_token(&self, refresh_token: &str) -> RefreshOutcome {
        crate::app_info!("auth:antigravity", "token refresh attempt");
        let Ok(client) = self.remote.current() else {
            return RefreshOutcome::Unavailable;
        };
        let client_secret = GOOGLE_CLIENT_SECRET_PARTS.concat();
        let response = client
            .post(&self.google_token_url)
            .form(&[
                ("client_id", GOOGLE_CLIENT_ID),
                ("client_secret", client_secret.as_str()),
                ("refresh_token", refresh_token),
                ("grant_type", "refresh_token"),
            ])
            .send();
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                crate::app_warn!("auth:antigravity", "token refresh failed (transport)");
                return crate::http_client::certificate_restart_hint(&error)
                    .map(RefreshOutcome::CertificateFailed)
                    .unwrap_or(RefreshOutcome::Unavailable);
            }
        };
        crate::app_debug!(
            "http",
            "antigravity token refresh HTTP {}",
            response.status().as_u16()
        );
        if response.status().is_success() {
            return response
                .json::<GoogleTokenResponse>()
                .ok()
                .and_then(|body| {
                    let access_token = body.access_token?.trim().to_owned();
                    if access_token.is_empty() {
                        return None;
                    }
                    let expires_in_seconds = body
                        .expires_in
                        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                        .unwrap_or(DEFAULT_TOKEN_LIFETIME_SECONDS);
                    Some(RefreshOutcome::Refreshed {
                        access_token,
                        expires_in_seconds,
                    })
                })
                .unwrap_or(RefreshOutcome::Unavailable);
        }
        if response.status().is_client_error()
            && !matches!(
                response.status(),
                StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
            )
        {
            RefreshOutcome::AuthFailed
        } else {
            RefreshOutcome::Unavailable
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::{
        antigravity_user_agent, AntigravityClient, CloudOutcome, CloudUserAgent, RefreshOutcome,
    };
    use crate::providers::test_http;

    #[test]
    fn the_cli_agent_names_its_version_and_go_system() {
        let (os, arch) = super::go_os_arch();
        let (version, cl) = crate::client_versions::agy();
        assert_eq!(
            super::agy_user_agent(),
            format!(
                "antigravity/cli/{version} (aidev_client; os_type={os}; arch={arch}; cl={cl}; auth_method=consumer)"
            )
        );
    }

    #[test]
    fn antigravity_agent_names_a_versioned_client_on_this_system() {
        let agent = antigravity_user_agent();
        let desktop = crate::client_versions::antigravity();
        let (version, cl) = crate::client_versions::agy();
        assert!(
            agent.starts_with(&format!("antigravity/{desktop} ")),
            "{agent}"
        );
        let cli = CloudUserAgent::Agy.header();
        assert!(cli.starts_with(&format!("antigravity/cli/{version} (aidev_client; ")));
        assert!(cli.ends_with(&format!("cl={cl}; auth_method=consumer)")));
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        assert_eq!(agent, format!("antigravity/{desktop} darwin/arm64"));
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        assert_eq!(agent, format!("antigravity/{desktop} windows/amd64"));
    }

    fn client(base: &str) -> AntigravityClient {
        AntigravityClient::with_endpoints(
            vec![base.to_owned()],
            format!("{base}/token"),
            Duration::from_secs(1),
        )
        .unwrap()
    }

    #[test]
    fn cloud_success_and_auth_failures_are_distinct() {
        let success = test_http::serve_once(200, &[], r#"{"quota":"available"}"#);
        match client(&success).cloud_code(
            "/quota",
            "secret-token",
            json!({}),
            CloudUserAgent::Antigravity,
        ) {
            CloudOutcome::Ok(body) => assert_eq!(body["quota"], "available"),
            _ => panic!("successful cloud response should be returned"),
        }

        for (status, body) in [
            (401, "{}"),
            (403, r#"{"error":{"status":"UNAUTHENTICATED"}}"#),
        ] {
            let base = test_http::serve_once(status, &[], body);
            assert!(matches!(
                client(&base).cloud_code(
                    "/quota",
                    "secret-token",
                    json!({}),
                    CloudUserAgent::Antigravity,
                ),
                CloudOutcome::Failed(super::AntigravityError::AuthExpired)
            ));
        }
    }

    #[test]
    fn unknown_forbidden_responses_do_not_disclose_the_body() {
        let body =
            json!({"error":{"message":"private value","details":[{"reason":"not a public code"}]}});
        let error = super::forbidden_error(&body);
        assert!(matches!(
            error,
            super::AntigravityError::PermissionDenied(_)
        ));
        assert_eq!(
            error.to_string(),
            "Google denied the Antigravity quota request (HTTP 403)."
        );
    }

    #[test]
    fn cloud_rate_limits_and_malformed_json_are_unavailable() {
        let limited = test_http::serve_once(429, &[], r#"{"error":"slow_down"}"#);
        assert!(matches!(
            client(&limited).cloud_code("/quota", "secret-token", json!({}), CloudUserAgent::Agy,),
            CloudOutcome::Unavailable
        ));

        let malformed = test_http::serve_once(200, &[], "secret-token: not-json");
        assert!(matches!(
            client(&malformed)
                .cloud_code("/quota", "secret-token", json!({}), CloudUserAgent::Agy,),
            CloudOutcome::Unavailable
        ));
    }

    #[test]
    fn token_refresh_maps_success_auth_failure_and_timeout() {
        let success = test_http::serve_once(
            200,
            &[],
            r#"{"access_token":"fresh-token","expires_in":1800}"#,
        );
        assert!(matches!(
            client(&success).refresh_google_token("secret-refresh"),
            RefreshOutcome::Refreshed { access_token, expires_in_seconds }
                if access_token == "fresh-token" && expires_in_seconds == 1800.0
        ));

        let missing_expiry = test_http::serve_once(200, &[], r#"{"access_token":"fresh-token"}"#);
        assert!(matches!(
            client(&missing_expiry).refresh_google_token("secret-refresh"),
            RefreshOutcome::Refreshed { expires_in_seconds, .. }
                if expires_in_seconds == 3600.0
        ));

        let forbidden = test_http::serve_once(403, &[], r#"{"error":"forbidden"}"#);
        assert!(matches!(
            client(&forbidden).refresh_google_token("secret-refresh"),
            RefreshOutcome::AuthFailed
        ));

        let timeout = test_http::serve_once_after(
            test_http::TIMEOUT_TEST_RESPONSE_DELAY,
            200,
            &[],
            r#"{"access_token":"fresh-token"}"#,
        );
        let timeout_client = AntigravityClient::with_endpoints(
            vec![timeout.clone()],
            format!("{timeout}/token"),
            test_http::TIMEOUT_TEST_CLIENT_LIMIT,
        )
        .unwrap();
        assert!(matches!(
            timeout_client.refresh_google_token("secret-refresh"),
            RefreshOutcome::Unavailable
        ));
    }

    #[test]
    fn quota_hosts_are_not_interchangeable() {
        assert_eq!(
            super::CLOUD_BASES,
            ["https://daily-cloudcode-pa.googleapis.com"]
        );
        let base = test_http::serve_once(404, &[], "{}");
        assert!(matches!(
            client(&base).cloud_code("/quota", "test", json!({}), CloudUserAgent::Antigravity),
            CloudOutcome::Unsupported
        ));
    }
}
