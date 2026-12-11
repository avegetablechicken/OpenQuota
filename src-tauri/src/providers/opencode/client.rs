use std::{io::Read, time::Duration};

use reqwest::StatusCode;
use serde_json::Value;

use super::OpenCodeError;

const GO_USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
/// The 30 days the card shows; the export counts whole UTC days, including today.
const USAGE_EXPORT_URL: &str = "https://opencode.ai/console/api/v2/usage/export?range=30d";
const MAX_EXPORT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub(super) struct UsageResponse {
    pub(super) status: StatusCode,
    pub(super) body: Value,
}

#[derive(Debug)]
pub(super) struct ExportResponse {
    pub(super) status: StatusCode,
    pub(super) text: String,
}

pub(super) struct OpenCodeClient {
    client: crate::http_client::ProviderClient,
    usage_url: String,
    export_url: String,
}

impl OpenCodeClient {
    pub(super) fn new() -> Result<Self, OpenCodeError> {
        Self::with_endpoints(GO_USAGE_URL, USAGE_EXPORT_URL, Duration::from_secs(15))
    }

    fn with_endpoints(
        usage_url: &str,
        export_url: &str,
        timeout: Duration,
    ) -> Result<Self, OpenCodeError> {
        Ok(Self {
            client: crate::http_client::ProviderClient::new("opencode", move |builder| {
                builder
                    .connect_timeout(Duration::from_secs(8))
                    .timeout(timeout)
                    .user_agent(concat!("OpenQuota/", env!("CARGO_PKG_VERSION")))
            })
            .map_err(|_| OpenCodeError::ConnectionFailed)?,
            usage_url: usage_url.into(),
            export_url: export_url.into(),
        })
    }

    pub(super) fn fetch_go_usage(&self, api_key: &str) -> Result<UsageResponse, OpenCodeError> {
        let started = std::time::Instant::now();
        let response = self
            .client
            .current()
            .map_err(|_| OpenCodeError::ConnectionFailed)?
            .get(&self.usage_url)
            .bearer_auth(api_key)
            .header("Accept", "application/json")
            .send()
            .map_err(|_| {
                crate::app_warn!("http", "opencode go usage request failed (transport)");
                OpenCodeError::ConnectionFailed
            })?;
        let status = response.status();
        crate::app_debug!(
            "http",
            "opencode go usage HTTP {} ({}ms)",
            status.as_u16(),
            started.elapsed().as_millis()
        );
        let body = response
            .text()
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or(Value::Null);
        Ok(UsageResponse { status, body })
    }

    /// The workspace's usage export. OpenCode Go keys are Console API keys for their workspace.
    pub(super) fn fetch_usage_export(
        &self,
        api_key: &str,
    ) -> Result<ExportResponse, OpenCodeError> {
        let started = std::time::Instant::now();
        let response = self
            .client
            .current()
            .map_err(|_| OpenCodeError::ConnectionFailed)?
            .get(&self.export_url)
            .bearer_auth(api_key)
            .header("Accept", "text/csv")
            .send()
            .map_err(|_| {
                crate::app_warn!("http", "opencode usage export request failed (transport)");
                OpenCodeError::ConnectionFailed
            })?;
        let status = response.status();
        crate::app_debug!(
            "http",
            "opencode usage export HTTP {} ({}ms)",
            status.as_u16(),
            started.elapsed().as_millis()
        );
        let text = if status.is_success() {
            read_export(response)?
        } else {
            String::new()
        };
        Ok(ExportResponse { status, text })
    }
}

#[cfg(test)]
impl OpenCodeClient {
    pub(super) fn for_test(url: &str, timeout: Duration) -> Self {
        Self::for_test_export(url, "http://127.0.0.1:1", timeout)
    }

    pub(super) fn for_test_export(usage_url: &str, export_url: &str, timeout: Duration) -> Self {
        Self::with_endpoints(usage_url, export_url, timeout)
            .expect("test OpenCode endpoints should be valid")
    }
}

/// Bound the decoded stream even when the server omits Content-Length or uses compression.
fn read_export(reader: impl Read) -> Result<String, OpenCodeError> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_EXPORT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OpenCodeError::ConnectionFailed)?;
    if bytes.len() > MAX_EXPORT_BYTES {
        return Err(OpenCodeError::InvalidResponse);
    }
    String::from_utf8(bytes).map_err(|_| OpenCodeError::InvalidResponse)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_reader_stops_after_the_first_excess_byte() {
        let limit = MAX_EXPORT_BYTES as u64;
        let mut body = std::io::repeat(b'x').take(limit * 2);
        assert_eq!(read_export(&mut body), Err(OpenCodeError::InvalidResponse));
        assert_eq!(body.limit(), limit - 1);
        assert_eq!(
            read_export(std::io::repeat(b'x').take(limit))
                .unwrap()
                .len(),
            MAX_EXPORT_BYTES
        );
        assert_eq!(
            read_export(&[0xff][..]),
            Err(OpenCodeError::InvalidResponse)
        );
    }
}
