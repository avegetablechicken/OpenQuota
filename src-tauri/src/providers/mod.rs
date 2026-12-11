pub mod antigravity;
pub mod api_key;
pub mod claude;
pub mod cliproxyapi;
pub mod codex;
pub(crate) mod connections;
pub mod copilot;
pub mod credential_store;
pub mod cursor;
mod detection;
pub mod devin;
pub mod grok;
pub mod kimi;
mod local_usage;
pub mod minimax;
pub mod opencode;
pub mod openrouter;
mod registry;
pub mod relay;
pub mod sub2api;
#[cfg(test)]
pub mod test_http;
pub mod upstream_accounts;
pub mod zai;

pub use detection::{detect_local_credentials, CredentialProbeResults, CredentialProbeStatus};
pub(crate) use local_usage::gemini_cli::gemini_directory;
pub use local_usage::log_usage::ScannedUsage;
pub use registry::ProviderRegistry;

use crate::models::{
    ApiKeyStatus, ProviderDefinition, ProviderErrorKind, ProviderLink, ProviderSnapshot,
    ResetClaimOutcome, ResetCreditKind,
};

pub fn provider_family(provider_id: &str) -> &str {
    provider_id
        .split_once('@')
        .map(|(family, _)| family)
        .unwrap_or(provider_id)
}

pub fn remember_default_account(
    storage: &crate::storage::Storage,
    family: &str,
    identity: &str,
) -> Result<(), crate::storage::StorageError> {
    let records = storage.load_provider_account_records(family)?;
    if records
        .iter()
        .any(|(known_identity, provider_id, _)| known_identity == identity && provider_id == family)
    {
        return Ok(());
    }
    if records
        .iter()
        .any(|(known_identity, provider_id, _)| known_identity == identity || provider_id == family)
    {
        return Ok(());
    }
    storage.save_provider_account_record(family, identity, family, "{}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheIdentity<'a> {
    Unscoped,
    Resolved(&'a str),
    Unresolved,
    Unavailable,
}

pub struct AccountRefresh {
    pub family: &'static str,
    pub provider_id: &'static str,
    pub identity: String,
}

pub struct ProviderRefresh {
    pub snapshot: ProviderSnapshot,
    pub source: crate::models::SnapshotSource,
    pub cache_identity: Option<String>,
    pub account: Option<AccountRefresh>,
    /// The usage history could not be read this time: keep the cached history of the same cache
    /// identity instead of the snapshot's, which is empty or incomplete.
    pub keep_previous_history: bool,
}

impl<'a> CacheIdentity<'a> {
    pub fn resolved_value(self) -> Option<&'a str> {
        match self {
            Self::Resolved(value) => Some(value),
            Self::Unscoped | Self::Unresolved | Self::Unavailable => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ProviderError {
    kind: ProviderErrorKind,
    message: String,
    discard_snapshot: bool,
}

impl ProviderError {
    pub fn new(kind: ProviderErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            discard_snapshot: false,
        }
    }

    pub fn from_display(kind: ProviderErrorKind, error: impl std::fmt::Display) -> Self {
        Self::new(kind, error.to_string())
    }

    pub fn kind(&self) -> ProviderErrorKind {
        self.kind
    }

    pub fn without_snapshot(mut self) -> Self {
        self.discard_snapshot = true;
        self
    }

    pub fn discards_snapshot(&self) -> bool {
        self.discard_snapshot
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnofficialConnectionKind {
    Sub2Api,
    CliProxyApi,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnofficialRoute {
    pub kind: UnofficialConnectionKind,
    /// Specific upstream this card/connection targets, or None for a Sub2API subscription with
    /// a custom Base URL that may serve whichever upstream routes to it.
    pub upstream: Option<upstream_accounts::Upstream>,
    /// Normalized server or gateway base URL.
    pub base_url: String,
    /// Optional named Codex model_provider or Claude settings name.
    pub named_provider: Option<String>,
}

/// A reset credit a provider's snapshot offered, as the card names it to claim it.
#[derive(Debug, Clone)]
pub struct ResetCreditClaim {
    /// The credit's `claim_account`.
    pub account: Option<String>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub kind: Option<ResetCreditKind>,
    /// Names one claim: a retry carries the same id.
    pub request_id: String,
}

pub trait UsageProvider: Send + Sync {
    fn definition(&self) -> ProviderDefinition;
    fn has_local_credentials(&self) -> bool;
    fn refresh(&self) -> Result<ProviderSnapshot, ProviderError>;

    /// Claims a reset credit its snapshot offered. None for a provider without resets to claim.
    fn claim_reset_credit(&self, _claim: &ResetCreditClaim) -> Option<ResetClaimOutcome> {
        None
    }

    /// An account-scoped snapshot metric to invalidate after a successful reset claim.
    fn reset_inventory_metric(&self) -> Option<&'static str> {
        None
    }

    /// Runtime capability, independent of UI source-note text.
    fn supports_local_usage(&self) -> bool {
        false
    }

    /// Local-device history is independent of credentials and online quota requests.
    /// Providers declaring supports_local_usage must return Some; the default is never scheduled.
    fn refresh_local_usage(&self) -> Option<Result<ScannedUsage, ProviderError>> {
        None
    }

    fn display_name(&self) -> String {
        self.definition().display_name
    }

    /// Dynamic links for this provider when they depend on runtime configuration (such as a
    /// self-hosted server's Base URL). Returns `None` to use [`ProviderDefinition::links`].
    fn dynamic_links(&self) -> Option<Vec<ProviderLink>> {
        None
    }

    fn manual_refresh_only(&self) -> bool {
        false
    }

    fn can_reuse_saved_snapshot(&self, _snapshot: &ProviderSnapshot) -> bool {
        false
    }

    fn joins_active_refresh(&self) -> bool {
        false
    }

    fn refresh_for_service(&self) -> Result<ProviderRefresh, ProviderError> {
        let snapshot = self.refresh()?;
        Ok(ProviderRefresh {
            keep_previous_history: false,
            snapshot,
            source: crate::models::SnapshotSource::Live,
            cache_identity: self.cache_identity().resolved_value().map(str::to_owned),
            account: None,
        })
    }

    /// Refreshes like `refresh_for_service`, but may first hand `preview` a snapshot whose
    /// quotas are live and whose usage histories are not loaded yet. The service uses this
    /// only for unofficial (connection-configured) providers, whose latency it cannot assume,
    /// and keeps the last same-identity histories on screen until the final result arrives.
    fn refresh_for_service_with_preview(
        &self,
        _preview: &dyn Fn(ProviderRefresh),
    ) -> Result<ProviderRefresh, ProviderError> {
        self.refresh_for_service()
    }

    fn cache_identity(&self) -> CacheIdentity<'_> {
        CacheIdentity::Unscoped
    }

    fn supports_account_names(&self) -> bool {
        false
    }

    fn supports_api_key_configuration(&self) -> bool {
        false
    }

    fn supports_connection_configuration(&self) -> bool {
        false
    }

    fn upstream_provider_id(&self) -> Option<&'static str> {
        None
    }

    /// Non-secret routing metadata for unofficial (Sub2API / CLIProxyAPI) connections,
    /// read from memory/marker without touching the credential store.
    fn unofficial_route(&self) -> Option<UnofficialRoute> {
        None
    }

    fn account_identity(&self) -> Option<&str> {
        None
    }

    fn api_key_status(&self) -> Option<Result<ApiKeyStatus, ProviderError>> {
        None
    }

    fn save_api_key(&self, _value: &str) -> Result<(), ProviderError> {
        Err(ProviderError::new(
            ProviderErrorKind::Internal,
            "That provider does not accept an API key.",
        ))
    }

    fn delete_api_key(&self) -> Result<(), ProviderError> {
        Err(ProviderError::new(
            ProviderErrorKind::Internal,
            "That provider does not accept an API key.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        antigravity, claude, codex, copilot, cursor, devin, grok, kimi, minimax, opencode,
        openrouter, remember_default_account, zai, ProviderError,
    };
    use crate::models::ProviderErrorKind;
    use tempfile::tempdir;

    #[test]
    fn remembered_default_account_is_stable_across_identity_changes() {
        let directory = tempdir().unwrap();
        let storage =
            crate::storage::Storage::open(&directory.path().join("openquota.db")).unwrap();

        remember_default_account(&storage, "codex", "identity-a").unwrap();
        remember_default_account(&storage, "codex", "identity-b").unwrap();

        assert_eq!(
            storage.load_provider_account_records("codex").unwrap(),
            [("identity-a".into(), "codex".into(), "{}".into())]
        );
    }

    #[test]
    fn provider_errors_expose_only_the_safe_message() {
        let error = ProviderError::new(
            ProviderErrorKind::Network,
            "Could not connect to the provider.",
        );

        assert_eq!(error.kind(), ProviderErrorKind::Network);
        assert_eq!(error.to_string(), "Could not connect to the provider.");
        assert!(!error.to_string().contains("secret-token"));
    }

    #[test]
    fn provider_quick_links_match_the_declared_browser_destinations() {
        let links = |definition: crate::models::ProviderDefinition| {
            definition
                .links
                .into_iter()
                .map(|link| (link.label, link.url))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            links(claude::definition()),
            [
                ("Status".into(), "https://status.anthropic.com/".into()),
                (
                    "Dashboard".into(),
                    "https://claude.ai/settings/usage".into()
                ),
            ]
        );
        assert_eq!(
            links(codex::definition()),
            [
                ("Status".into(), "https://status.openai.com/".into()),
                (
                    "Dashboard".into(),
                    "https://chatgpt.com/codex/settings/usage".into()
                ),
            ]
        );
        assert_eq!(
            links(cursor::definition()),
            [
                ("Status".into(), "https://status.cursor.com/".into()),
                (
                    "Dashboard".into(),
                    "https://www.cursor.com/dashboard".into()
                ),
            ]
        );
        assert!(links(antigravity::definition()).is_empty());
        assert_eq!(
            links(copilot::definition()),
            [
                ("Status".into(), "https://www.githubstatus.com/".into()),
                (
                    "Dashboard".into(),
                    "https://github.com/settings/billing".into()
                ),
            ]
        );
        assert_eq!(
            links(devin::definition()),
            [(
                "Dashboard".into(),
                "https://app.devin.ai/settings/plans".into()
            )]
        );
        assert_eq!(
            links(grok::definition()),
            [("Usage".into(), "https://grok.com/?_s=usage".into())]
        );
        assert_eq!(
            links(opencode::definition()),
            [("Dashboard".into(), "https://opencode.ai/auth".into())]
        );
        assert_eq!(
            links(openrouter::definition()),
            [
                ("Activity".into(), "https://openrouter.ai/activity".into()),
                (
                    "Credits".into(),
                    "https://openrouter.ai/settings/credits".into()
                ),
            ]
        );
        assert_eq!(
            links(zai::definition()),
            [
                (
                    "Dashboard".into(),
                    "https://z.ai/manage-apikey/coding-plan/personal/my-plan".into()
                ),
                (
                    "API Keys".into(),
                    "https://z.ai/manage-apikey/apikey-list".into()
                ),
            ]
        );
        assert_eq!(
            links(kimi::definition()),
            [
                (
                    "Dashboard".into(),
                    "https://www.kimi.com/code/console".into()
                ),
                (
                    "API Keys".into(),
                    "https://www.kimi.com/code/console".into()
                ),
            ]
        );
        assert_eq!(
            links(minimax::definition()),
            [
                (
                    "Dashboard".into(),
                    "https://platform.minimax.io/console/plan".into()
                ),
                (
                    "API Keys".into(),
                    "https://platform.minimax.io/console/access".into()
                ),
            ]
        );
    }
}
