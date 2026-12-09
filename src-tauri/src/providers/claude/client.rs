use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{auth::ClaudeOAuthConfig, ClaudeError};
use crate::providers::relay::{UpstreamRequest, UpstreamResponse};

/// A usage answer: its status, JSON body (null when it has none), `Retry-After` seconds and the
/// server clock's offset from this one.
pub(crate) type UsageResponse = (StatusCode, Value, Option<u64>, Option<i64>);
// Isolate logins and OAuth endpoints without retaining raw access tokens.
type UsageKey = (String, [u8; 32]);

#[derive(Clone)]
struct SupplementalUsageState {
    until: Instant,
    consecutive_rate_limits: u32,
}

const SUPPLEMENTAL_SUCCESS_COOLDOWN_SECONDS: u64 = 30 * 60;
const SUPPLEMENTAL_BASE_BACKOFF_SECONDS: u64 = 5 * 60;
const SUPPLEMENTAL_MAX_BACKOFF_SECONDS: u64 = 6 * 60 * 60;

fn supplemental_backoff_seconds(consecutive_rate_limits: u32, retry_after: Option<u64>) -> u64 {
    let shift = consecutive_rate_limits.saturating_sub(1).min(10);
    let doubled = SUPPLEMENTAL_BASE_BACKOFF_SECONDS
        .saturating_mul(1_u64 << shift)
        .min(SUPPLEMENTAL_MAX_BACKOFF_SECONDS);
    let requested = retry_after
        .unwrap_or(0)
        .min(SUPPLEMENTAL_MAX_BACKOFF_SECONDS);
    doubled.max(requested)
}

fn needs_supplemental_cedar_ember(body: &Value) -> bool {
    match body.get("cedar_ember") {
        None | Some(Value::Null) => true,
        Some(Value::Object(block)) => matches!(
            block.get("ineligible_reason").and_then(Value::as_str),
            Some("cli_version" | "surface")
        ),
        Some(_) => false,
    }
}

fn merge_supplemental_cedar_ember(legacy: &mut Value, supplemental: &Value) {
    if let (Some(target), Some(cedar_ember)) =
        (legacy.as_object_mut(), supplemental.get("cedar_ember"))
    {
        target.insert("cedar_ember".to_owned(), cedar_ember.clone());
    }
}

const OAUTH_SCOPES: &str =
    "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";
const OAUTH_BETA: &str = "oauth-2025-04-20";
// Banked resets (`cedar_ember`) require a Claude Code 2.1.280+ CLI User-Agent;
// 2.1.322 also exposes Fable weekly-refund metadata (`gives_back_weekly`).
pub(crate) const USAGE_USER_AGENT: &str = "claude-cli/2.1.322 (external, cli)";
pub(crate) const LEGACY_USER_AGENT: &str = "claude-code/2.1.69";
/// The usage endpoint of Claude's own OAuth host.
pub(crate) const OFFICIAL_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// The query of the usage request: banked resets included.
pub(crate) const USAGE_QUERY: &[(&str, &str)] = &[("cedar_ember", "1")];
/// The query of the reset status a claim reads first: banked resets, without spend.
pub(crate) const RESET_STATUS_QUERY: &[(&str, &str)] = &[("cedar_ember", "1"), ("skip_spend", "1")];

/// Claude's usage request as `user_agent`, sent directly or through a relay.
pub(crate) fn usage_request(
    url: &str,
    token: &str,
    query: &[(&str, &str)],
    user_agent: &str,
    cli_app_header: bool,
) -> Result<UpstreamRequest, ClaudeError> {
    let mut parsed_url = reqwest::Url::parse(url).map_err(|_| ClaudeError::InvalidOAuthUrl)?;
    parsed_url.query_pairs_mut().extend_pairs(query);
    let request = UpstreamRequest::get(parsed_url.as_str())
        .bearer(token.trim())
        .header("Accept", "application/json")
        .header("anthropic-beta", OAUTH_BETA)
        .header("User-Agent", user_agent);
    Ok(if cli_app_header {
        request.header("x-app", "cli")
    } else {
        request
    })
}

/// Claude Code's request for the login's profile, which names its account and organization.
pub(crate) fn profile_request(url: &str, token: &str) -> UpstreamRequest {
    UpstreamRequest::get(url)
        .bearer(token.trim())
        .header("Accept", "application/json")
        .header("anthropic-beta", OAUTH_BETA)
        .header("x-app", "cli")
        .header("User-Agent", USAGE_USER_AGENT)
}

/// Claude Code's request to redeem one banked reset; `request_id` makes a retry redeem it at
/// most once.
pub(crate) fn redeem_reset_credit_request(
    url: &str,
    token: &str,
    grant_id: &str,
    request_id: &str,
) -> UpstreamRequest {
    UpstreamRequest::post_json(
        url,
        &json!({
            "program": "cedar_ember",
            "grant_id": grant_id,
            "request_id": request_id,
        }),
    )
    .bearer(token.trim())
    .header("Accept", "application/json")
    .header("anthropic-beta", OAUTH_BETA)
    .header("x-app", "cli")
    .header("User-Agent", USAGE_USER_AGENT)
}

/// Reads a usage answer, with its retry delay and the server clock's offset.
pub(crate) fn read_usage(response: &UpstreamResponse) -> Result<UsageResponse, ClaudeError> {
    let now = Utc::now();
    let clock_offset = response
        .header("date")
        .and_then(|value| clock_offset_seconds(value, now));
    let retry_after = response
        .header("retry-after")
        .and_then(|value| parse_retry_after(value, now));
    let status = response.status;
    let body = match serde_json::from_str::<Value>(&response.body) {
        Ok(body) => body,
        Err(_) => {
            crate::app_warn!(
                "http",
                "claude usage response is not JSON (HTTP {})",
                status.as_u16()
            );
            if status.is_success() {
                return Err(ClaudeError::InvalidResponse);
            }
            // Preserve HTTP failures, including authentication and rate-limit handling,
            // even when a proxy returns an empty body or an HTML error page.
            Value::Null
        }
    };
    Ok((status, body, retry_after, clock_offset))
}

#[derive(Debug, Deserialize)]
pub struct ClaudeRefreshResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<f64>,
    /// Claude Code records when the refresh token itself expires.
    #[serde(default)]
    pub refresh_token_expires_in: Option<f64>,
    /// The scopes granted, which Claude Code records.
    #[serde(default)]
    pub scope: Option<String>,
}

#[derive(Clone)]
pub struct ClaudeClient {
    client: crate::http_client::ProviderClient,
    supplemental_usage_state: Arc<Mutex<HashMap<UsageKey, SupplementalUsageState>>>,
}

impl ClaudeClient {
    pub fn new() -> Result<Self, ClaudeError> {
        Self::with_timeout(std::time::Duration::from_secs(15))
    }

    pub fn new_no_redirect() -> Result<Self, ClaudeError> {
        let timeout = std::time::Duration::from_secs(30);
        Ok(Self {
            client: crate::http_client::ProviderClient::new("claude", move |builder| {
                builder
                    .timeout(timeout)
                    .redirect(reqwest::redirect::Policy::none())
            })
            .map_err(|_| ClaudeError::ConnectionFailed)?,
            supplemental_usage_state: Default::default(),
        })
    }

    fn with_timeout(timeout: std::time::Duration) -> Result<Self, ClaudeError> {
        Ok(Self {
            client: crate::http_client::ProviderClient::new("claude", move |builder| {
                builder.timeout(timeout)
            })
            .map_err(|_| ClaudeError::ConnectionFailed)?,
            supplemental_usage_state: Default::default(),
        })
    }

    pub fn for_provider(&self, provider_id: &str, settings: std::path::PathBuf) -> Self {
        Self {
            client: self
                .client
                .for_provider(provider_id)
                .with_claude_settings(settings),
            supplemental_usage_state: self.supplemental_usage_state.clone(),
        }
    }

    pub fn fetch_usage(
        &self,
        token: &str,
        config: &ClaudeOAuthConfig,
    ) -> Result<UsageResponse, ClaudeError> {
        // Default to the legacy User-Agent for regular quota polling to avoid
        // Anthropic's aggressive 429 filtering on `claude-cli/*` usage calls.
        let mut legacy = self.fetch_usage_once(
            token,
            &config.usage_url,
            USAGE_QUERY,
            LEGACY_USER_AGENT,
            false,
        )?;
        if !legacy.0.is_success() || !needs_supplemental_cedar_ember(&legacy.1) {
            return Ok(legacy);
        }

        let key = (
            config.usage_url.clone(),
            Sha256::digest(token.trim()).into(),
        );
        let now = Instant::now();
        let existing = self
            .supplemental_usage_state
            .lock()
            .ok()
            .and_then(|states| states.get(&key).cloned());
        if existing.as_ref().is_some_and(|state| state.until > now) {
            return Ok(legacy);
        }

        // Supplement with `claude-cli/*` to fetch `cedar_ember` reset metadata,
        // applying capped exponential backoff on HTTP 429 and never failing the
        // successful legacy reading.
        let prev_rate_limits = existing
            .as_ref()
            .map_or(0, |state| state.consecutive_rate_limits);
        match self.fetch_usage_once(
            token,
            &config.usage_url,
            USAGE_QUERY,
            USAGE_USER_AGENT,
            true,
        ) {
            Ok(supplemental) if supplemental.0.is_success() => {
                if let Ok(mut states) = self.supplemental_usage_state.lock() {
                    states.insert(
                        key,
                        SupplementalUsageState {
                            until: Instant::now()
                                + Duration::from_secs(SUPPLEMENTAL_SUCCESS_COOLDOWN_SECONDS),
                            consecutive_rate_limits: 0,
                        },
                    );
                }
                merge_supplemental_cedar_ember(&mut legacy.1, &supplemental.1);
                Ok(legacy)
            }
            Ok(supplemental) if supplemental.0 == StatusCode::TOO_MANY_REQUESTS => {
                let consecutive = prev_rate_limits.saturating_add(1);
                let pause = supplemental_backoff_seconds(consecutive, supplemental.2);
                if let Ok(mut states) = self.supplemental_usage_state.lock() {
                    states.insert(
                        key,
                        SupplementalUsageState {
                            until: Instant::now() + Duration::from_secs(pause),
                            consecutive_rate_limits: consecutive,
                        },
                    );
                }
                Ok(legacy)
            }
            Ok(_) | Err(_) => {
                if let Ok(mut states) = self.supplemental_usage_state.lock() {
                    states.insert(
                        key,
                        SupplementalUsageState {
                            until: Instant::now()
                                + Duration::from_secs(SUPPLEMENTAL_BASE_BACKOFF_SECONDS),
                            consecutive_rate_limits: prev_rate_limits,
                        },
                    );
                }
                Ok(legacy)
            }
        }
    }

    /// A successful redemption makes cached reset inventory obsolete. Allow a fresh
    /// supplemental reading, while preserving server rate-limit backoff.
    pub(crate) fn invalidate_reset_inventory(&self) {
        if let Ok(mut states) = self.supplemental_usage_state.lock() {
            states.retain(|_, state| state.consecutive_rate_limits > 0);
        }
    }

    fn fetch_usage_once(
        &self,
        token: &str,
        url: &str,
        query: &[(&str, &str)],
        user_agent: &str,
        cli_app_header: bool,
    ) -> Result<UsageResponse, ClaudeError> {
        let started = std::time::Instant::now();
        let spec = usage_request(url, token, query, user_agent, cli_app_header)?;
        let request = spec.apply(
            self.client
                .current()
                .map_err(|_| ClaudeError::ConnectionFailed)?
                .get(&spec.url),
        );
        let response = request.send().map_err(|error| {
            crate::app_warn!("http", "claude usage request failed (transport)");
            crate::http_client::certificate_restart_hint(&error)
                .map(ClaudeError::CertificateFailed)
                .unwrap_or(ClaudeError::ConnectionFailed)
        })?;
        let status = response.status();
        crate::app_debug!(
            "http",
            "claude usage HTTP {} ({}ms)",
            status.as_u16(),
            started.elapsed().as_millis()
        );
        let headers = response
            .headers()
            .iter()
            .filter(|(name, _)| matches!(name.as_str(), "date" | "retry-after"))
            .filter_map(|(name, value)| {
                Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect();
        let body = match response.text() {
            Ok(body) => body,
            Err(_) if status.is_success() => return Err(ClaudeError::InvalidResponse),
            Err(_) => String::new(),
        };
        read_usage(&UpstreamResponse {
            status,
            headers,
            body,
        })
    }

    pub fn fetch_reset_status(
        &self,
        token: &str,
        config: &ClaudeOAuthConfig,
    ) -> Result<(StatusCode, Value), ClaudeError> {
        let (status, body, _, _) = self.fetch_usage_once(
            token,
            &config.usage_url,
            RESET_STATUS_QUERY,
            USAGE_USER_AGENT,
            true,
        )?;
        Ok((status, body))
    }

    pub fn fetch_profile(
        &self,
        token: &str,
        config: &ClaudeOAuthConfig,
    ) -> Result<(StatusCode, Value), ClaudeError> {
        let started = std::time::Instant::now();
        let spec = profile_request(&config.profile_url(), token);
        let response = spec
            .apply(
                self.client
                    .current()
                    .map_err(|_| ClaudeError::ConnectionFailed)?
                    .get(&spec.url),
            )
            .send()
            .map_err(|error| {
                crate::app_warn!("http", "claude profile request failed (transport)");
                crate::http_client::certificate_restart_hint(&error)
                    .map(ClaudeError::CertificateFailed)
                    .unwrap_or(ClaudeError::ConnectionFailed)
            })?;
        let status = response.status();
        crate::app_debug!(
            "http",
            "claude profile HTTP {} ({}ms)",
            status.as_u16(),
            started.elapsed().as_millis()
        );
        let body = response.json().unwrap_or(Value::Null);
        Ok((status, body))
    }

    pub fn redeem_reset_credit(
        &self,
        token: &str,
        config: &ClaudeOAuthConfig,
        organization_uuid: &str,
        grant_id: &str,
        request_id: &str,
    ) -> Result<(StatusCode, Value), ClaudeError> {
        let started = std::time::Instant::now();
        let spec = redeem_reset_credit_request(
            &config.reset_rate_limits_url(organization_uuid),
            token,
            grant_id,
            request_id,
        );
        let response = spec
            .apply(
                self.client
                    .current()
                    .map_err(|_| ClaudeError::ConnectionFailed)?
                    .post(&spec.url),
            )
            .send()
            .map_err(|error| {
                crate::app_warn!("http", "claude reset-credit redeem failed (transport)");
                crate::http_client::certificate_restart_hint(&error)
                    .map(ClaudeError::CertificateFailed)
                    .unwrap_or(ClaudeError::ConnectionFailed)
            })?;
        let status = response.status();
        crate::app_debug!(
            "http",
            "claude reset-credit redeem HTTP {} ({}ms)",
            status.as_u16(),
            started.elapsed().as_millis()
        );
        let body = response.json().unwrap_or(Value::Null);
        Ok((status, body))
    }

    pub fn refresh_token(
        &self,
        token: &str,
        config: &ClaudeOAuthConfig,
    ) -> Result<ClaudeRefreshResponse, ClaudeError> {
        let started = std::time::Instant::now();
        crate::app_info!("auth:claude", "token refresh attempt");
        let response = self
            .client
            .current()
            .map_err(|_| ClaudeError::ConnectionFailed)?
            .post(&config.refresh_url)
            .json(&json!({
                "grant_type": "refresh_token",
                "refresh_token": token,
                "client_id": config.client_id,
                "scope": OAUTH_SCOPES
            }))
            .send()
            .map_err(|error| {
                crate::app_warn!("auth:claude", "token refresh failed (transport)");
                crate::http_client::certificate_restart_hint(&error)
                    .map(ClaudeError::CertificateFailed)
                    .unwrap_or(ClaudeError::ConnectionFailed)
            })?;
        let status = response.status();
        crate::app_debug!(
            "http",
            "claude token refresh HTTP {} ({}ms)",
            status.as_u16(),
            started.elapsed().as_millis()
        );
        if !status.is_success() {
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::BAD_REQUEST) {
                let body = response.json::<Value>().ok();
                let code = body.as_ref().and_then(|body| {
                    body.get("error")
                        .and_then(Value::as_str)
                        .or_else(|| body.get("error_description").and_then(Value::as_str))
                });
                if code == Some("invalid_grant") {
                    return Err(ClaudeError::SessionExpired);
                }
            }
            return Err(ClaudeError::RequestFailed(status.as_u16()));
        }
        let refreshed: ClaudeRefreshResponse =
            response.json().map_err(|_| ClaudeError::InvalidResponse)?;
        if refreshed.access_token.trim().is_empty() {
            return Err(ClaudeError::TokenExpired);
        }
        crate::app_info!("auth:claude", "token refresh succeeded");
        Ok(refreshed)
    }
}

fn clock_offset_seconds(value: &str, now: DateTime<Utc>) -> Option<i64> {
    let server = DateTime::parse_from_rfc2822(value.trim()).ok()?.to_utc();
    Some(server.signed_duration_since(now).num_seconds())
}

/// Longest cooldown honored from `Retry-After`; larger values would overflow
/// chrono arithmetic and are never meaningful for a polling client.
const MAX_RETRY_AFTER_SECONDS: u64 = 24 * 60 * 60;

fn parse_retry_after(value: &str, now: DateTime<Utc>) -> Option<u64> {
    let value = value.trim();
    let seconds = if let Ok(seconds) = value.parse::<u64>() {
        seconds
    } else {
        let date = DateTime::parse_from_rfc2822(value).ok()?.to_utc();
        let milliseconds = date.signed_duration_since(now).num_milliseconds().max(0) as u64;
        milliseconds.div_ceil(1000)
    };
    Some(seconds.min(MAX_RETRY_AFTER_SECONDS))
}

#[cfg(test)]
mod tests {
    use reqwest::StatusCode;

    use chrono::{TimeZone, Utc};

    use super::{parse_retry_after, ClaudeClient};
    use crate::providers::{
        claude::{auth::ClaudeOAuthConfig, ClaudeError},
        test_http,
    };

    fn config(base: &str) -> ClaudeOAuthConfig {
        ClaudeOAuthConfig {
            usage_url: format!("{base}/usage"),
            refresh_url: format!("{base}/token"),
            client_id: "test-client".into(),
        }
    }

    #[test]
    fn server_clock_offsets_and_time_zones() {
        let now = Utc.with_ymd_and_hms(2026, 10, 30, 12, 0, 0).unwrap();
        for date in [
            "Fri, 30 Oct 2026 18:00:00 GMT",
            "Sat, 31 Oct 2026 02:00:00 +0800",
        ] {
            assert_eq!(super::clock_offset_seconds(date, now), Some(6 * 3600));
        }
        assert_eq!(
            super::clock_offset_seconds("Fri, 30 Oct 2026 06:00:00 GMT", now),
            Some(-6 * 3600)
        );
        assert_eq!(super::clock_offset_seconds("invalid", now), None);
    }

    #[test]
    fn usage_response_preserves_server_clock_offset() {
        let server = Utc::now() + chrono::Duration::hours(6);
        let date = server.to_rfc2822();
        let base = test_http::serve_once(
            200,
            &[("date", &date)],
            r#"{"five_hour":{"utilization":2}}"#,
        );
        let (_, _, _, offset) = ClaudeClient::new()
            .unwrap()
            .fetch_usage("test-token", &config(&base))
            .unwrap();
        assert!((offset.unwrap() - 6 * 3600).abs() <= 2);
    }

    #[test]
    fn usage_success_reads_json_and_retry_after() {
        let base = test_http::serve_once(200, &[("retry-after", "120")], r#"{"plan":"max"}"#);
        let (status, body, retry_after, _) = ClaudeClient::new()
            .unwrap()
            .fetch_usage("secret-token", &config(&base))
            .unwrap();

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["plan"], "max");
        assert_eq!(retry_after, Some(120));
    }

    #[test]
    fn malformed_usage_and_timeout_return_safe_errors() {
        let malformed = test_http::serve_once(200, &[], "secret-token: not-json");
        let error = ClaudeClient::new()
            .unwrap()
            .fetch_usage("secret-token", &config(&malformed))
            .unwrap_err();
        assert!(matches!(error, ClaudeError::InvalidResponse));
        assert!(!error.to_string().contains("secret-token"));

        let timeout = test_http::serve_once_after(
            test_http::TIMEOUT_TEST_RESPONSE_DELAY,
            200,
            &[],
            r#"{"plan":"max"}"#,
        );
        let error = ClaudeClient::with_timeout(test_http::TIMEOUT_TEST_CLIENT_LIMIT)
            .unwrap()
            .fetch_usage("secret-token", &config(&timeout))
            .unwrap_err();
        assert!(matches!(error, ClaudeError::ConnectionFailed));
        assert!(!error.to_string().contains("secret-token"));
    }

    #[test]
    fn non_json_usage_errors_preserve_http_status_and_retry_after() {
        for (code, response) in [
            (502, ""),
            (401, "unauthorized"),
            (403, "<html>denied</html>"),
            (429, "busy"),
        ] {
            let base = test_http::serve_once(code, &[("retry-after", "120")], response);
            let (status, body, retry_after, _) = ClaudeClient::new()
                .unwrap()
                .fetch_usage("fake-access-token", &config(&base))
                .unwrap();
            assert_eq!(status.as_u16(), code);
            assert_eq!(body, serde_json::Value::Null);
            assert_eq!(retry_after, Some(120));
        }
    }

    #[test]
    fn refresh_distinguishes_auth_failures_and_rate_limits() {
        let forbidden = test_http::serve_once(400, &[], r#"{"error":"invalid_grant"}"#);
        assert!(matches!(
            ClaudeClient::new()
                .unwrap()
                .refresh_token("secret-refresh", &config(&forbidden)),
            Err(ClaudeError::SessionExpired)
        ));

        let limited = test_http::serve_once(429, &[], r#"{"error":"slow_down"}"#);
        assert!(matches!(
            ClaudeClient::new()
                .unwrap()
                .refresh_token("secret-refresh", &config(&limited)),
            Err(ClaudeError::RequestFailed(429))
        ));
    }

    #[test]
    fn refresh_does_not_misclassify_an_unrecognized_400_as_expired() {
        let base = test_http::serve_once(400, &[], "<html>Bad Gateway</html>");
        assert!(matches!(
            ClaudeClient::new()
                .unwrap()
                .refresh_token("secret-refresh", &config(&base)),
            Err(ClaudeError::RequestFailed(400))
        ));
    }

    #[test]
    fn retry_after_accepts_seconds_and_http_dates() {
        let now = Utc.with_ymd_and_hms(2015, 10, 21, 7, 27, 0).unwrap();
        assert_eq!(parse_retry_after("120", now), Some(120));
        assert_eq!(
            parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT", now),
            Some(60)
        );
        assert_eq!(
            parse_retry_after("100000000000000", now),
            Some(super::MAX_RETRY_AFTER_SECONDS)
        );
        assert_eq!(
            parse_retry_after("Fri, 31 Dec 9999 23:59:59 GMT", now),
            Some(super::MAX_RETRY_AFTER_SECONDS)
        );
    }

    /// Captures each request so cooldown tests verify which agent reached the server.
    fn usage_server(
        responses: Vec<(u16, Option<u64>)>,
    ) -> (
        String,
        std::sync::mpsc::Receiver<String>,
        std::thread::JoinHandle<()>,
    ) {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::mpsc,
            thread,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            for (status, retry) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0_u8; 4096];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                sender.send(String::from_utf8(request).unwrap()).unwrap();
                let body = r#"{"five_hour":{"utilization":12}}"#;
                let header = retry
                    .map(|seconds| format!("Retry-After: {seconds}\r\n"))
                    .unwrap_or_default();
                write!(stream,
                    "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n{header}\r\n{body}",
                    body.len()
                ).unwrap();
            }
        });
        (format!("http://{address}"), receiver, server)
    }

    #[test]
    fn reset_inventory_invalidation_preserves_rate_limit_backoff() {
        let (base, _receiver, server) =
            usage_server(vec![(200, None), (429, Some(600)), (200, None)]);
        let client = ClaudeClient::new().unwrap();
        let config = config(&base);
        client.fetch_usage("test-token", &config).unwrap();
        client.invalidate_reset_inventory();
        // Only the legacy request runs: the supplemental 429 backoff still applies.
        client.fetch_usage("test-token", &config).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn legacy_is_default_and_supplemental_cli_backs_off_exponentially_with_cap() {
        use sha2::{Digest, Sha256};
        use std::time::{Duration, Instant};

        // 1. Legacy 200 -> supplemental 429 (1st: 5m = 300s) -> returns legacy 200
        // 2. Derived client during cooldown -> legacy 200 only (no supplemental)
        // 3. Different token -> legacy 200 -> supplemental 200 (30m cooldown)
        // 4. Different endpoint -> legacy 200 -> supplemental 200
        // 5. Expire 1st cooldown -> legacy 200 -> supplemental 429 (2nd: 10m = 600s)
        // 6. Expire 2nd cooldown -> legacy 200 -> supplemental 429 with huge Retry-After -> capped at 6h
        // 7. Expire 3rd cooldown -> legacy 200 -> supplemental 200 -> resets consecutive_rate_limits to 0
        let (base, receiver, server) = usage_server(vec![
            (200, None),
            (429, None),
            (200, None),
            (200, None),
            (200, None),
            (200, None),
            (200, None),
            (200, None),
            (429, None),
            (200, None),
            (429, Some(86400)),
            (200, None),
            (200, None),
        ]);
        let config = config(&base);
        let client = ClaudeClient::new().unwrap();
        let key = (
            config.usage_url.clone(),
            Sha256::digest("secret-token").into(),
        );

        let before = Instant::now();
        let (status, body, _, _) = client.fetch_usage("secret-token", &config).unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["five_hour"]["utilization"], 12);
        {
            let state = client.supplemental_usage_state.lock().unwrap()[&key].clone();
            assert_eq!(state.consecutive_rate_limits, 1);
            assert!(state.until >= before + Duration::from_secs(300));
            assert!(state.until <= Instant::now() + Duration::from_secs(300));
        }

        // Provider-specific clients and clones must retain the same cooldown.
        let dir = tempfile::tempdir().unwrap();
        let derived = client
            .clone()
            .for_provider("claude", dir.path().join("settings.json"));
        derived.fetch_usage("secret-token", &config).unwrap();

        // Isolated by token and endpoint.
        client.fetch_usage("other-token", &config).unwrap();
        let other_endpoint = ClaudeOAuthConfig {
            usage_url: format!("{base}/other"),
            ..config.clone()
        };
        client.fetch_usage("secret-token", &other_endpoint).unwrap();

        // Expire 1st cooldown -> 2nd consecutive 429 doubles pause to 600s.
        client
            .supplemental_usage_state
            .lock()
            .unwrap()
            .get_mut(&key)
            .unwrap()
            .until = Instant::now() - Duration::from_secs(1);
        let before = Instant::now();
        let (status, _, _, _) = client.fetch_usage("secret-token", &config).unwrap();
        assert_eq!(status, StatusCode::OK);
        {
            let state = client.supplemental_usage_state.lock().unwrap()[&key].clone();
            assert_eq!(state.consecutive_rate_limits, 2);
            assert!(state.until >= before + Duration::from_secs(600));
            assert!(state.until <= Instant::now() + Duration::from_secs(600));
        }

        // Expire 2nd cooldown -> 3rd 429 with huge Retry-After is capped at 6h.
        client
            .supplemental_usage_state
            .lock()
            .unwrap()
            .get_mut(&key)
            .unwrap()
            .until = Instant::now() - Duration::from_secs(1);
        let before = Instant::now();
        let (status, _, _, _) = client.fetch_usage("secret-token", &config).unwrap();
        assert_eq!(status, StatusCode::OK);
        {
            let state = client.supplemental_usage_state.lock().unwrap()[&key].clone();
            assert_eq!(state.consecutive_rate_limits, 3);
            assert!(
                state.until
                    >= before + Duration::from_secs(super::SUPPLEMENTAL_MAX_BACKOFF_SECONDS)
            );
            assert!(
                state.until
                    <= Instant::now()
                        + Duration::from_secs(super::SUPPLEMENTAL_MAX_BACKOFF_SECONDS)
            );
        }

        // Expire 3rd cooldown -> supplemental 200 resets consecutive_rate_limits to 0.
        client
            .supplemental_usage_state
            .lock()
            .unwrap()
            .get_mut(&key)
            .unwrap()
            .until = Instant::now() - Duration::from_secs(1);
        let before = Instant::now();
        let (status, _, _, _) = client.fetch_usage("secret-token", &config).unwrap();
        assert_eq!(status, StatusCode::OK);
        {
            let state = client.supplemental_usage_state.lock().unwrap()[&key].clone();
            assert_eq!(state.consecutive_rate_limits, 0);
            assert!(
                state.until
                    >= before + Duration::from_secs(super::SUPPLEMENTAL_SUCCESS_COOLDOWN_SECONDS)
            );
        }

        server.join().unwrap();
        let requests: Vec<_> = receiver.try_iter().collect();
        assert_eq!(requests.len(), 13);
        let expected_agents = [
            super::LEGACY_USER_AGENT,
            super::USAGE_USER_AGENT,
            super::LEGACY_USER_AGENT,
            super::LEGACY_USER_AGENT,
            super::USAGE_USER_AGENT,
            super::LEGACY_USER_AGENT,
            super::USAGE_USER_AGENT,
            super::LEGACY_USER_AGENT,
            super::USAGE_USER_AGENT,
            super::LEGACY_USER_AGENT,
            super::USAGE_USER_AGENT,
            super::LEGACY_USER_AGENT,
            super::USAGE_USER_AGENT,
        ];
        for (index, agent) in expected_agents.iter().enumerate() {
            let request = requests[index].to_ascii_lowercase();
            assert!(
                request.contains(&format!("user-agent: {agent}")),
                "request {index}: {request}"
            );
            assert_eq!(
                request.contains("x-app: cli"),
                *agent == super::USAGE_USER_AGENT
            );
        }
        assert!(requests[0].starts_with("GET /usage?cedar_ember=1 HTTP/1.1"));
        assert!(requests[5].starts_with("GET /other?cedar_ember=1 HTTP/1.1"));
    }

    #[test]
    fn supplemental_backoff_doubles_and_caps_at_six_hours() {
        assert_eq!(super::supplemental_backoff_seconds(1, None), 300);
        assert_eq!(super::supplemental_backoff_seconds(2, None), 600);
        assert_eq!(super::supplemental_backoff_seconds(3, None), 1200);
        assert_eq!(super::supplemental_backoff_seconds(4, None), 2400);
        assert_eq!(super::supplemental_backoff_seconds(5, None), 4800);
        assert_eq!(super::supplemental_backoff_seconds(6, None), 9600);
        assert_eq!(super::supplemental_backoff_seconds(7, None), 19200);
        assert_eq!(super::supplemental_backoff_seconds(8, None), 21600);
        assert_eq!(super::supplemental_backoff_seconds(20, None), 21600);
        assert_eq!(super::supplemental_backoff_seconds(1, Some(5400)), 5400);
        assert_eq!(super::supplemental_backoff_seconds(1, Some(99999)), 21600);
    }

    #[test]
    fn legacy_non_success_returns_immediately_without_calling_supplemental() {
        for legacy_status in [401, 403, 429, 500, 503] {
            let (base, receiver, server) = usage_server(vec![(legacy_status, Some(1800))]);
            let client = ClaudeClient::new().unwrap();
            let (status, _, retry, _) = client.fetch_usage("same-token", &config(&base)).unwrap();
            server.join().unwrap();
            assert_eq!(status.as_u16(), legacy_status);
            assert_eq!(retry, Some(1800));
            let requests: Vec<_> = receiver.try_iter().collect();
            assert_eq!(requests.len(), 1);
            assert!(requests[0].contains(super::LEGACY_USER_AGENT));
        }
    }

    #[test]
    fn failed_supplemental_responses_never_override_legacy_success() {
        for supplemental_status in [401, 403, 429, 500, 503] {
            let (base, receiver, server) =
                usage_server(vec![(200, None), (supplemental_status, Some(60))]);
            let client = ClaudeClient::new().unwrap();
            let (status, body, _, _) = client.fetch_usage("same-token", &config(&base)).unwrap();
            server.join().unwrap();
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["five_hour"]["utilization"], 12);
            let requests: Vec<_> = receiver.try_iter().collect();
            assert_eq!(requests.len(), 2);
            assert!(requests[0].contains(super::LEGACY_USER_AGENT));
            assert!(requests[1].contains(super::USAGE_USER_AGENT));
        }
    }

    #[test]
    fn eligible_cedar_ember_in_legacy_skips_supplemental_request() {
        let base = test_http::serve_once(
            200,
            &[],
            r#"{"five_hour":{"utilization":12},"cedar_ember":{"eligible":true,"grants":[]}}"#,
        );
        let (status, body, _, _) = ClaudeClient::new()
            .unwrap()
            .fetch_usage("test-token", &config(&base))
            .unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["cedar_ember"]["eligible"], true);
    }

    #[test]
    fn reset_redeem_sends_cedar_ember_payload_to_organization_endpoint() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::mpsc,
            thread,
            time::Duration,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            loop {
                let mut chunk = [0_u8; 1024];
                let count = stream.read(&mut chunk).unwrap();
                request.extend_from_slice(&chunk[..count]);
                let text = String::from_utf8_lossy(&request);
                let Some(header_end) = text.find("\r\n\r\n") else {
                    continue;
                };
                let content_length = text[..header_end]
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if request.len() >= header_end + 4 + content_length {
                    break;
                }
            }
            sender
                .send(String::from_utf8_lossy(&request).into_owned())
                .unwrap();
            let body = r#"{"result":"reset","cleared":["five_hour","seven_day"]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let base = format!("http://{address}");
        let (status, body) = ClaudeClient::new_no_redirect()
            .unwrap()
            .redeem_reset_credit(
                "secret-token",
                &config(&base),
                "550e8400-e29b-41d4-a716-446655440000",
                "grant_1",
                "req-123",
            )
            .unwrap();
        server.join().unwrap();

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["result"], "reset");
        let request = receiver.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(request.starts_with(
            "POST /api/organizations/550e8400-e29b-41d4-a716-446655440000/reset_rate_limits HTTP/1.1"
        ));
        assert!(request.contains("\"program\":\"cedar_ember\""));
        assert!(request.contains("\"grant_id\":\"grant_1\""));
        assert!(request.contains("\"request_id\":\"req-123\""));
        assert!(request
            .to_ascii_lowercase()
            .contains("anthropic-beta: oauth-2025-04-20"));
        assert!(request.to_ascii_lowercase().contains("x-app: cli"));
    }
}
