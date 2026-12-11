mod account_history;
mod client;
mod database;
mod mapper;
mod paths;
mod record;
mod scanner;

use std::sync::{Arc, Mutex, OnceLock};

use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::{
    models::{
        MetricDefinition, MetricSection, ProviderDefinition, ProviderErrorKind, ProviderLink,
        ProviderSnapshot, UsageHistories, UsageHistory, UsagePeriodSelection,
    },
    pricing::{ModelPricing, PricingStore},
};

use self::{
    client::OpenCodeClient,
    mapper::map_go_usage,
    paths::OpenCodePaths,
    scanner::{OpenCodeUsageScanner, USAGE_SOURCE_NOTE},
};

use super::{CacheIdentity, ProviderError, ProviderRefresh, UsageProvider};

pub(crate) fn scan_routed_usage_into(
    now: DateTime<Utc>,
    pricing: &ModelPricing,
    card_id: &str,
    accumulator: &mut super::local_usage::card_usage::DailyUsageAccumulator,
) -> Result<bool, OpenCodeError> {
    OpenCodeUsageScanner::new(OpenCodePaths::new()).scan_into(now, pricing, card_id, accumulator)
}

pub(crate) fn definition() -> ProviderDefinition {
    ProviderDefinition {
        id: "opencode".into(),
        display_name: "OpenCode".into(),
        short_name: "OC".into(),
        fallback_enabled: false,
        local_usage_source_note: Some(USAGE_SOURCE_NOTE.into()),
        links: vec![ProviderLink::new("Dashboard", "https://opencode.ai/auth")],
        metrics: vec![
            MetricDefinition::quota(
                "opencode.session",
                "Session",
                "session",
                true,
                true,
                MetricSection::AlwaysVisible,
                false,
                "S",
            ),
            MetricDefinition::quota(
                "opencode.weekly",
                "Weekly",
                "weekly",
                false,
                true,
                MetricSection::AlwaysVisible,
                false,
                "W",
            ),
            MetricDefinition::quota(
                "opencode.monthly",
                "Monthly",
                "monthly",
                false,
                true,
                MetricSection::AlwaysVisible,
                false,
                "M",
            ),
            MetricDefinition::trend("opencode.trend"),
            MetricDefinition::usage(
                "opencode.today",
                "Today",
                UsagePeriodSelection::Today,
                MetricSection::OnDemand,
                "T",
            ),
            MetricDefinition::usage(
                "opencode.yesterday",
                "Yesterday",
                UsagePeriodSelection::Yesterday,
                MetricSection::OnDemand,
                "Y",
            ),
            MetricDefinition::usage(
                "opencode.last30",
                "Last 30 Days",
                UsagePeriodSelection::Last30Days,
                MetricSection::OnDemand,
                "30",
            ),
        ],
    }
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenCodeError {
    #[error("OpenCode was not detected. Sign in to OpenCode Go or use OpenCode locally first.")]
    NotDetected,
    #[error("OpenCode login data could not be read. Sign in to OpenCode Go again.")]
    CredentialsUnreadable,
    #[error("The OpenCode data directory could not be read.")]
    DataDirectoryUnreadable,
    #[error("OpenCode local usage data is temporarily unavailable.")]
    DatabaseUnreadable,
    #[error("OpenCode Go login data is invalid or expired. Sign in to OpenCode Go again.")]
    InvalidAuth,
    #[error("OpenCode Go subscription required.")]
    GoSubscriptionRequired,
    #[error("Could not reach OpenCode Go. Check your internet connection.")]
    ConnectionFailed,
    #[error("OpenCode Go returned an invalid usage response.")]
    InvalidResponse,
    #[error("OpenCode Go usage request failed (HTTP {0}).")]
    RequestFailed(u16),
}

impl From<OpenCodeError> for ProviderError {
    fn from(error: OpenCodeError) -> Self {
        let kind = match error {
            OpenCodeError::InvalidAuth | OpenCodeError::NotDetected => {
                ProviderErrorKind::Authentication
            }
            OpenCodeError::GoSubscriptionRequired => ProviderErrorKind::Permission,
            OpenCodeError::CredentialsUnreadable => ProviderErrorKind::CredentialStorage,
            OpenCodeError::DataDirectoryUnreadable | OpenCodeError::DatabaseUnreadable => {
                ProviderErrorKind::LocalData
            }
            OpenCodeError::ConnectionFailed => ProviderErrorKind::Network,
            OpenCodeError::RequestFailed(429) => ProviderErrorKind::RateLimited,
            OpenCodeError::RequestFailed(500..=599) => ProviderErrorKind::Network,
            OpenCodeError::InvalidResponse | OpenCodeError::RequestFailed(_) => {
                ProviderErrorKind::InvalidResponse
            }
        };
        ProviderError::new(kind, error.to_string())
    }
}

pub struct OpenCodeProvider {
    paths: OpenCodePaths,
    /// `OPENCODE_GO_API_KEY`: a Go workspace key that takes priority over OpenCode's own login.
    configured_go_key: Option<zeroize::Zeroizing<String>>,
    configured_identity: OnceLock<String>,
    last_cli_identity: Mutex<Option<String>>,
    scanner: OpenCodeUsageScanner,
    client: Result<OpenCodeClient, OpenCodeError>,
    pricing: Arc<PricingStore>,
    now: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl OpenCodeProvider {
    pub fn new(pricing: Arc<PricingStore>) -> Self {
        let paths = OpenCodePaths::new();
        Self {
            configured_go_key: std::env::var("OPENCODE_GO_API_KEY")
                .ok()
                .map(zeroize::Zeroizing::new),
            configured_identity: OnceLock::new(),
            last_cli_identity: Mutex::new(None),
            scanner: OpenCodeUsageScanner::new(paths.clone()),
            paths,
            client: OpenCodeClient::new(),
            pricing,
            now: Arc::new(Utc::now),
        }
    }

    #[cfg(test)]
    fn with_dependencies(
        paths: OpenCodePaths,
        client: OpenCodeClient,
        pricing: Arc<PricingStore>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            configured_go_key: None,
            configured_identity: OnceLock::new(),
            last_cli_identity: Mutex::new(None),
            scanner: OpenCodeUsageScanner::new(paths.clone()),
            paths,
            client: Ok(client),
            pricing,
            now: Arc::new(move || now),
        }
    }

    fn go_key(&self) -> Result<Option<zeroize::Zeroizing<String>>, OpenCodeError> {
        if let Some(value) = self.configured_key() {
            return Ok(Some(zeroize::Zeroizing::new(value.to_owned())));
        }
        self.paths.go_api_key()
    }

    fn configured_key(&self) -> Option<&str> {
        self.configured_go_key
            .as_ref()
            .map(|key| key.trim())
            .filter(|key| !key.is_empty())
    }

    /// The snapshot, and whether its account history could not be read (so the cached one stays).
    fn refresh_snapshot(
        &self,
        key: Option<&str>,
    ) -> Result<(ProviderSnapshot, bool), OpenCodeError> {
        let now = (self.now)();
        let Some(key) = key else {
            if self.paths.database_files()?.is_empty() {
                return Err(OpenCodeError::NotDetected);
            }
            // No online source has been refreshed. Local success/failure determines availability.
            return Ok((
                snapshot(None, Vec::new(), Vec::new(), DateTime::UNIX_EPOCH),
                false,
            ));
        };
        let client = self.client.as_ref().map_err(|error| *error)?;
        let quotas = map_go_usage(client.fetch_go_usage(key)?, now)?;
        let history = self.account_history(client, key, now);
        let history_failed = matches!(history, AccountHistory::Failed);
        let warnings = if history_failed {
            vec!["OpenCode account usage history could not be refreshed.".to_owned()]
        } else {
            Vec::new()
        };
        let mut snapshot = snapshot(Some("Go".into()), quotas, warnings, now);
        if let AccountHistory::Read(history) = history {
            snapshot.usage_histories.account = Some(*history);
        }
        Ok((snapshot, history_failed))
    }

    /// The account history is additive: failing to read it never hides the Go quotas.
    fn account_history(
        &self,
        client: &OpenCodeClient,
        key: &str,
        now: DateTime<Utc>,
    ) -> AccountHistory {
        let response = match client.fetch_usage_export(key) {
            Ok(response) => response,
            Err(_) => return AccountHistory::Failed,
        };
        match response.status.as_u16() {
            200..=299 => {
                account_history::account_history(&response.text, now, &self.pricing.current())
                    .map_or(AccountHistory::Failed, |history| {
                        AccountHistory::Read(Box::new(history))
                    })
            }
            // Members of a shared workspace cannot read its usage; that is not a failure.
            403 => AccountHistory::Unavailable,
            status => {
                crate::app_warn!("http", "opencode usage export HTTP {status}");
                AccountHistory::Failed
            }
        }
    }
}

enum AccountHistory {
    Read(Box<UsageHistory>),
    Unavailable,
    Failed,
}

impl UsageProvider for OpenCodeProvider {
    fn definition(&self) -> ProviderDefinition {
        definition()
    }

    fn supports_local_usage(&self) -> bool {
        true
    }

    fn refresh_local_usage(&self) -> Option<Result<crate::providers::ScannedUsage, ProviderError>> {
        Some(
            self.scanner
                .scan((self.now)(), &self.pricing.current())
                .map(|scan| {
                    // A missing optional local source is normal for Go-only users.
                    scan.map(|scan| crate::providers::ScannedUsage {
                        history: scan.usage,
                        warnings: scan.warnings,
                    })
                    .unwrap_or_default()
                })
                .map_err(ProviderError::from),
        )
    }

    fn has_local_credentials(&self) -> bool {
        match self.go_key() {
            Ok(Some(_)) | Err(OpenCodeError::CredentialsUnreadable) => true,
            Ok(None) | Err(_) => self.scanner.has_hosted_usage(),
        }
    }

    fn cache_identity(&self) -> CacheIdentity<'_> {
        // An environment key is fixed for this run. Discovering a CLI login can take
        // seconds, so defer its account cache until the worker has verified the key.
        match self.configured_key() {
            Some(key) => CacheIdentity::Resolved(
                self.configured_identity
                    .get_or_init(|| workspace_identity(key)),
            ),
            None => CacheIdentity::Unavailable,
        }
    }

    fn refresh(&self) -> Result<ProviderSnapshot, ProviderError> {
        self.refresh_for_service().map(|refresh| refresh.snapshot)
    }

    fn refresh_for_service(&self) -> Result<ProviderRefresh, ProviderError> {
        // Compute the identity from the exact key used for both requests. Re-reading the
        // login after the requests could associate the result with a different workspace.
        let key = self
            .go_key()
            .map_err(|error| ProviderError::from(error).without_snapshot())?;
        let key = key.as_ref().map(|key| key.as_str());
        let identity = key.map(workspace_identity);
        let result = self.refresh_snapshot(key);
        if self.configured_key().is_none() {
            let mut last = self
                .last_cli_identity
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match &result {
                Ok(_) => last.clone_from(&identity),
                Err(error) if *last != identity => {
                    return Err(ProviderError::from(*error).without_snapshot());
                }
                Err(_) => {}
            }
        }
        let (snapshot, history_failed) = result.map_err(ProviderError::from)?;
        Ok(ProviderRefresh {
            source: crate::models::SnapshotSource::Live,
            snapshot,
            cache_identity: identity,
            account: None,
            keep_previous_history: history_failed,
        })
    }
}

fn workspace_identity(key: &str) -> String {
    crate::hashing::sha256_hex(key.as_bytes())
}

fn snapshot(
    plan: Option<String>,
    quotas: Vec<crate::models::QuotaWindow>,
    warnings: Vec<String>,
    refreshed_at: DateTime<Utc>,
) -> ProviderSnapshot {
    ProviderSnapshot {
        upstream_provider_id: None,
        accounts: None,
        provider_id: "opencode".into(),
        plan,
        quotas,
        value_metrics: Vec::new(),
        status_metrics: Vec::new(),
        notices: Vec::new(),
        usage_histories: UsageHistories::default(),
        warnings,
        refreshed_at,
    }
}

#[cfg(test)]
mod tests;
