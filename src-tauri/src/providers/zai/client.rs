use std::time::Duration;

use reqwest::{StatusCode, Url};
use serde_json::Value;

use super::ZaiError;

/// The platform an API key belongs to: Z.ai, or BigModel in China (`OPENQUOTA_ZAI_REGION=cn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Region {
    Global,
    China,
}

impl Region {
    fn configured(region: Option<&str>) -> Result<Self, ZaiError> {
        match region.unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "" | "global" => Ok(Self::Global),
            "cn" => Ok(Self::China),
            _ => Err(ZaiError::InvalidRegion),
        }
    }

    fn base(self) -> &'static str {
        match self {
            Self::Global => "https://api.z.ai",
            Self::China => "https://open.bigmodel.cn",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum AccountUsageKind {
    Legacy,
    Credits,
}

#[derive(Debug)]
pub struct ZaiResponse {
    pub status: StatusCode,
    pub body: Value,
}

pub struct ZaiClient {
    client: crate::http_client::ProviderClient,
    /// An invalid configured region fails each request, not the app's startup.
    region: Result<Region, ZaiError>,
    subscription_url: String,
    quota_url: String,
    legacy_usage_url: String,
    credit_usage_url: String,
}

impl ZaiClient {
    pub fn new() -> Result<Self, ZaiError> {
        let region = Region::configured(std::env::var("OPENQUOTA_ZAI_REGION").ok().as_deref());
        let base = region.unwrap_or(Region::Global).base();
        Self::with_endpoints(
            region,
            &format!("{base}/api/biz/subscription/list"),
            &format!("{base}/api/monitor/usage/quota/limit"),
            &format!("{base}/api/monitor/usage/model-usage"),
            &format!("{base}/api/monitor/credit-usage/usage-detail"),
            Duration::from_secs(15),
        )
    }

    fn with_endpoints(
        region: Result<Region, ZaiError>,
        subscription_url: &str,
        quota_url: &str,
        legacy_usage_url: &str,
        credit_usage_url: &str,
        timeout: Duration,
    ) -> Result<Self, ZaiError> {
        let client = crate::http_client::ProviderClient::new("zai", move |builder| {
            builder
                .connect_timeout(Duration::from_secs(8))
                .timeout(timeout)
                .user_agent(concat!("OpenQuota/", env!("CARGO_PKG_VERSION")))
        })
        .map_err(|_| ZaiError::ConnectionFailed)?;
        Ok(Self {
            client,
            region,
            subscription_url: subscription_url.to_owned(),
            quota_url: quota_url.to_owned(),
            legacy_usage_url: legacy_usage_url.to_owned(),
            credit_usage_url: credit_usage_url.to_owned(),
        })
    }

    pub fn fetch_quota(&self, api_key: &str) -> Result<ZaiResponse, ZaiError> {
        self.fetch(&self.quota_url, api_key, "quota")
    }

    pub fn fetch_subscription(&self, api_key: &str) -> Result<ZaiResponse, ZaiError> {
        self.fetch(&self.subscription_url, api_key, "subscription")
    }

    pub fn fetch_account_usage(
        &self,
        kind: AccountUsageKind,
        api_key: &str,
        start_time: &str,
        end_time: &str,
    ) -> Result<ZaiResponse, ZaiError> {
        let (url, endpoint) = match kind {
            AccountUsageKind::Legacy => (&self.legacy_usage_url, "legacy account usage"),
            AccountUsageKind::Credits => (&self.credit_usage_url, "credit account usage"),
        };
        let mut url = Url::parse(url).map_err(|_| ZaiError::InvalidResponse)?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("startTime", start_time)
                .append_pair("endTime", end_time)
                .append_pair("type", "1");
            if matches!(kind, AccountUsageKind::Credits) {
                query.append_pair("usageType", "MODEL");
            }
        }
        self.send(self.get(url, api_key)?, endpoint)
    }

    fn fetch(&self, url: &str, api_key: &str, endpoint: &str) -> Result<ZaiResponse, ZaiError> {
        self.send(self.get(url, api_key)?, endpoint)
    }

    /// A GET authorized as the key's platform expects: BigModel takes the bare key.
    fn get(
        &self,
        url: impl reqwest::IntoUrl,
        api_key: &str,
    ) -> Result<reqwest::blocking::RequestBuilder, ZaiError> {
        let region = self.region?;
        let request = self
            .client
            .current()
            .map_err(|_| ZaiError::ConnectionFailed)?
            .get(url);
        let request = match region {
            Region::Global => request.bearer_auth(api_key),
            Region::China => request.header(reqwest::header::AUTHORIZATION, api_key),
        };
        Ok(request.header("Accept", "application/json"))
    }

    fn send(
        &self,
        request: reqwest::blocking::RequestBuilder,
        endpoint: &str,
    ) -> Result<ZaiResponse, ZaiError> {
        let started = std::time::Instant::now();
        let response = request.send().map_err(|_| {
            crate::app_warn!("http", "zai {endpoint} request failed (transport)");
            ZaiError::ConnectionFailed
        })?;
        let status = response.status();
        crate::app_debug!(
            "http",
            "zai {endpoint} HTTP {} ({}ms)",
            status.as_u16(),
            started.elapsed().as_millis()
        );
        let text = response.text().map_err(|_| ZaiError::InvalidResponse)?;
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok(ZaiResponse { status, body })
    }
}

#[cfg(test)]
impl ZaiClient {
    pub fn for_test(
        subscription_url: &str,
        quota_url: &str,
        legacy_usage_url: &str,
        credit_usage_url: &str,
        timeout: Duration,
    ) -> Self {
        Self::with_endpoints(
            Ok(Region::Global),
            subscription_url,
            quota_url,
            legacy_usage_url,
            credit_usage_url,
            timeout,
        )
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Region, ZaiClient};
    use crate::providers::zai::ZaiError;

    #[test]
    fn provider_keys_are_scoped_to_one_selected_region() {
        assert_eq!(Region::configured(None).unwrap().base(), "https://api.z.ai");
        assert_eq!(
            Region::configured(Some(" CN ")).unwrap().base(),
            "https://open.bigmodel.cn"
        );
        assert!(Region::configured(Some("https://example.com")).is_err());
    }

    #[test]
    fn an_invalid_region_fails_requests_without_sending_them() {
        let client = ZaiClient::with_endpoints(
            Err(ZaiError::InvalidRegion),
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(
            client.fetch_quota("key").unwrap_err(),
            ZaiError::InvalidRegion
        );
    }
}
