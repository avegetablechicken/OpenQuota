mod agy_storage;
mod auth;
mod client;
mod discovery;
pub(crate) mod local_usage;
mod mapper;
pub(crate) mod relayed;
#[cfg(any(target_os = "macos", test))]
mod security_cli;

pub(crate) use self::mapper::started_reset;

use std::{env, path::PathBuf, sync::Arc, time::Duration};

use chrono::Utc;
use serde_json::{json, Value};
use thiserror::Error;

use crate::{
    child_process::{background_command, output_with_timeout},
    models::{
        MetricDefinition, MetricSection, ProviderDefinition, ProviderSnapshot, UsageHistories,
        UsagePeriodSelection,
    },
    pricing::PricingStore,
    storage::Storage,
};

use self::{
    auth::{
        credential_fingerprint, load_token, write_back_renewal, AccessTokenCache, SharedLogin,
        SystemLogin,
    },
    client::{AntigravityClient, CloudOutcome, CloudUserAgent, RefreshOutcome},
    discovery::discover,
    local_usage::{scan_local_usage, USAGE_SOURCE_NOTE},
    mapper::{parse_cli_usage, parse_plan, parse_quota_summary},
};

const QUOTA_SUMMARY_PATH: &str = "/v1internal:retrieveUserQuotaSummary";
const LOAD_CODE_ASSIST_PATH: &str = "/v1internal:loadCodeAssist";

pub(crate) fn definition() -> ProviderDefinition {
    ProviderDefinition {
        id: "antigravity".into(),
        display_name: "Antigravity".into(),
        short_name: "A".into(),
        fallback_enabled: false,
        local_usage_source_note: Some(USAGE_SOURCE_NOTE.into()),
        links: vec![],
        // Only untouched five-hour sessions have their rolling reset cleared.
        // Weekly retains its reset and follows the shared countdown rules.
        metrics: vec![
            MetricDefinition::quota(
                "antigravity.geminiPro",
                "Session",
                "geminiPro",
                true,
                true,
                MetricSection::AlwaysVisible,
                true,
                "S",
            ),
            MetricDefinition::quota(
                "antigravity.geminiWeekly",
                "Weekly",
                "geminiWeekly",
                true,
                true,
                MetricSection::AlwaysVisible,
                true,
                "W",
            ),
            MetricDefinition::quota(
                "antigravity.argonWeekly",
                "Argon Weekly",
                "argonWeekly",
                false,
                true,
                MetricSection::OnDemand,
                false,
                "AW",
            ),
            MetricDefinition::quota(
                "antigravity.claude",
                "Claude",
                "claude",
                true,
                true,
                MetricSection::OnDemand,
                false,
                "C",
            ),
            MetricDefinition::quota(
                "antigravity.claudeWeekly",
                "Claude Weekly",
                "claudeWeekly",
                true,
                true,
                MetricSection::OnDemand,
                false,
                "CW",
            ),
            MetricDefinition::trend("antigravity.trend"),
            MetricDefinition::usage(
                "antigravity.today",
                "Today",
                UsagePeriodSelection::Today,
                MetricSection::OnDemand,
                "T",
            ),
            MetricDefinition::usage(
                "antigravity.yesterday",
                "Yesterday",
                UsagePeriodSelection::Yesterday,
                MetricSection::OnDemand,
                "Y",
            ),
            MetricDefinition::usage(
                "antigravity.last30",
                "Last 30 Days",
                UsagePeriodSelection::Last30Days,
                MetricSection::OnDemand,
                "M",
            ),
        ],
    }
}

#[derive(Debug, Error)]
pub enum AntigravityError {
    #[error("Start Antigravity or run `agy` and try again.")]
    NotSignedIn,
    #[error("Antigravity sign-in expired. Open Antigravity or run `agy` to refresh.")]
    AuthExpired,
    #[error("{0}")]
    PermissionDenied(String),
    #[error("Antigravity credentials could not be read from secure storage.")]
    CredentialStoreUnreadable,
    #[error("Antigravity credentials are invalid. Sign in again in Antigravity or `agy`.")]
    InvalidCredentialData,
    #[error("Antigravity usage is temporarily unavailable. Try again shortly.")]
    Unavailable,
    #[error("{0}")]
    CertificateFailed(String),
    #[error("Local Antigravity usage transcripts could not be processed.")]
    LocalUsage,
}

impl From<crate::providers::local_usage::home_clients::FoldInUnavailable> for AntigravityError {
    fn from(_: crate::providers::local_usage::home_clients::FoldInUnavailable) -> Self {
        Self::LocalUsage
    }
}

pub struct AntigravityProvider {
    client: AntigravityClient,
    access_token_cache: AccessTokenCache,
    login: Box<dyn SharedLogin>,
    storage: Arc<Storage>,
    pricing: Arc<PricingStore>,
}

impl AntigravityProvider {
    pub fn new(
        cache_path: PathBuf,
        storage: Arc<Storage>,
        pricing: Arc<PricingStore>,
    ) -> Result<Self, AntigravityError> {
        Ok(Self {
            client: AntigravityClient::new()?,
            access_token_cache: AccessTokenCache::new(cache_path),
            login: Box::new(SystemLogin),
            storage,
            pricing,
        })
    }

    fn refresh_inner(&self) -> Result<ProviderSnapshot, AntigravityError> {
        let mut snapshot = self.refresh_quota()?;
        let now = Utc::now();
        snapshot.usage_histories = UsageHistories::default();
        snapshot.refreshed_at = now;
        Ok(snapshot)
    }

    fn refresh_quota(&self) -> Result<ProviderSnapshot, AntigravityError> {
        // The Antigravity CLI reads the account's windows itself; the desktop server and the
        // shared login are the fallback when it is missing or cannot answer.
        if let Some(executable) = cli_path() {
            let proxy = crate::http_client::provider_proxy("antigravity");
            match cli_quotas(&executable, proxy.as_deref()) {
                Ok(quotas) => {
                    let plan = discover()
                        .and_then(|server| {
                            self.client.call_language_server(&server, "GetUserStatus")
                        })
                        .as_ref()
                        .and_then(parse_plan);
                    return Ok(snapshot(plan, quotas));
                }
                Err(reason) => crate::app_warn!(
                    "antigravity",
                    "CLI quota check failed ({reason}); using local sources"
                ),
            }
        }
        self.refresh_quota_locally()
    }

    fn refresh_quota_locally(&self) -> Result<ProviderSnapshot, AntigravityError> {
        let local = discover().and_then(|server| {
            language_server_quotas(
                |method| self.client.call_language_server(&server, method),
                Utc::now(),
            )
        });
        if let Some((plan, quotas)) = local.as_ref().filter(|(_, quotas)| {
            ["geminiPro", "geminiWeekly"]
                .iter()
                .all(|id| quotas.iter().any(|q| q.id == *id))
        }) {
            return Ok(snapshot(plan.clone(), quotas.clone()));
        }
        // A desktop server can omit Gemini; ask with the CLI client before
        // accepting a partial reading.
        settle_partial_reading(local, self.refresh_from_login())
    }

    fn refresh_from_login(&self) -> Result<ProviderSnapshot, AntigravityError> {
        let keychain = match load_token(self.login.as_ref())? {
            Some(token) => token,
            None => {
                self.access_token_cache.discard();
                return Err(AntigravityError::NotSignedIn);
            }
        };
        let now = Utc::now();
        let cached = self
            .access_token_cache
            .load(keychain.refresh_token.as_deref(), now);
        let (access_tokens, access_is_expired) = access_token_candidates(&keychain, cached, now);

        let mut saw_auth_failure = access_is_expired;
        let mut saw_rejection = false;
        let mut saw_unavailable = false;
        for access_token in &access_tokens {
            match self.fetch_remote(access_token) {
                Ok(snapshot) => return Ok(snapshot),
                Err(AntigravityError::AuthExpired) => {
                    saw_auth_failure = true;
                    saw_rejection = true;
                }
                Err(AntigravityError::Unavailable) => saw_unavailable = true,
                Err(error) => return Err(error),
            }
        }
        // Another program may have renewed the login since it was read; use its token rather
        // than renewing again.
        if let Some(access_token) = saw_rejection
            .then(|| self.renewed_elsewhere(keychain.refresh_token.as_deref(), &access_tokens))
            .flatten()
        {
            match self.fetch_remote(&access_token) {
                Ok(snapshot) => return Ok(snapshot),
                Err(AntigravityError::AuthExpired) => {}
                Err(AntigravityError::Unavailable) => saw_unavailable = true,
                Err(error) => return Err(error),
            }
        }

        let refresh_token = keychain
            .refresh_token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty());
        if let Some(refresh_token) = refresh_token.filter(|_| {
            should_refresh_access_token(saw_auth_failure, !access_tokens.is_empty(), true)
        }) {
            match self.client.refresh_google_token(refresh_token) {
                RefreshOutcome::Refreshed {
                    access_token,
                    expires_in_seconds,
                } => {
                    crate::app_info!("auth:antigravity", "token refresh succeeded");
                    let now = Utc::now();
                    self.access_token_cache.store(
                        &access_token,
                        expires_in_seconds,
                        Some(refresh_token),
                        now,
                    );
                    write_back_renewal(
                        self.login.as_ref(),
                        refresh_token,
                        &access_token,
                        expires_in_seconds,
                        now,
                    );
                    return match self.fetch_remote(&access_token) {
                        Err(AntigravityError::AuthExpired) => {
                            self.access_token_cache.discard();
                            Err(AntigravityError::AuthExpired)
                        }
                        result => result,
                    };
                }
                RefreshOutcome::AuthFailed => {
                    self.access_token_cache.discard();
                    return Err(AntigravityError::AuthExpired);
                }
                RefreshOutcome::CertificateFailed(hint) => {
                    return Err(AntigravityError::CertificateFailed(hint))
                }
                RefreshOutcome::Unavailable => return Err(AntigravityError::Unavailable),
            }
        }
        Err(credential_failure(
            saw_auth_failure,
            saw_unavailable,
            !access_tokens.is_empty(),
        ))
    }

    /// The shared login's access token when it was renewed for the same sign-in after `tried`
    /// were read and has not expired.
    fn renewed_elsewhere(&self, refresh_token: Option<&str>, tried: &[String]) -> Option<String> {
        let current = load_token(self.login.as_ref()).ok().flatten()?;
        if credential_fingerprint(current.refresh_token.as_deref())?
            != credential_fingerprint(refresh_token)?
        {
            return None;
        }
        access_token_candidates(&current, None, Utc::now())
            .0
            .into_iter()
            .find(|token| !tried.contains(token))
    }

    fn fetch_remote(&self, token: &str) -> Result<ProviderSnapshot, AntigravityError> {
        fetch_remote_with(|path, body, user_agent| {
            self.client.cloud_code(path, token, body, user_agent)
        })
    }
}

/// Reads the account's quota from Cloud Code through `cloud`, which sends one request (path, body
/// and agent) as the account: directly, or through a relay.
pub(crate) fn fetch_remote_with(
    cloud: impl Fn(&str, Value, CloudUserAgent) -> CloudOutcome,
) -> Result<ProviderSnapshot, AntigravityError> {
    let assist = match cloud(
        LOAD_CODE_ASSIST_PATH,
        json!({}),
        CloudUserAgent::Antigravity,
    ) {
        CloudOutcome::Ok(value) => Some(value),
        _ => None,
    };
    let project = assist
        .as_ref()
        .and_then(|value| value.get("cloudaicompanionProject"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());
    let body = project
        .map(|project| json!({"project": project}))
        .unwrap_or_else(|| json!({}));
    let quotas = match cloud(QUOTA_SUMMARY_PATH, body, CloudUserAgent::Agy) {
        CloudOutcome::Ok(value) => parse_quota_summary(&value, Utc::now())
            .filter(|quotas| !quotas.is_empty())
            .ok_or(AntigravityError::Unavailable)?,
        CloudOutcome::Failed(error) => return Err(error),
        _ => return Err(AntigravityError::Unavailable),
    };
    Ok(snapshot(assist.as_ref().and_then(remote_plan), quotas))
}

fn access_token_candidates(
    source: &auth::AntigravityToken,
    cached: Option<String>,
    now: chrono::DateTime<Utc>,
) -> (Vec<String>, bool) {
    let access_is_expired = source.access_token.as_ref().is_some_and(|_| {
        source
            .expiry
            .is_some_and(|expiry| expiry <= now + chrono::Duration::seconds(60))
    });
    let mut candidates = Vec::new();
    if !access_is_expired {
        if let Some(access_token) = source
            .access_token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty())
        {
            candidates.push(access_token.to_owned());
        }
    }
    if let Some(cached) = cached.filter(|token| !token.trim().is_empty()) {
        if !candidates.iter().any(|token| token == &cached) {
            candidates.push(cached);
        }
    }
    (candidates, access_is_expired)
}

fn should_refresh_access_token(
    saw_auth_failure: bool,
    has_access_candidate: bool,
    has_refresh_token: bool,
) -> bool {
    has_refresh_token && (saw_auth_failure || !has_access_candidate)
}

fn credential_failure(
    saw_auth_failure: bool,
    saw_unavailable: bool,
    tried_access_token: bool,
) -> AntigravityError {
    if saw_auth_failure {
        AntigravityError::AuthExpired
    } else if saw_unavailable || tried_access_token {
        AntigravityError::Unavailable
    } else {
        AntigravityError::NotSignedIn
    }
}

fn remote_plan(value: &Value) -> Option<String> {
    let tier = ["/paidTier", "/currentTier"]
        .iter()
        .filter_map(|path| value.pointer(path))
        .find(|tier| tier.is_object())?;
    let raw = ["name", "id"]
        .iter()
        .find_map(|key| tier.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|raw| !raw.is_empty())?;
    for tier in ["Ultra", "Pro", "Free"] {
        if raw
            .to_ascii_lowercase()
            .contains(&tier.to_ascii_lowercase())
        {
            return Some(tier.into());
        }
    }
    Some(raw.strip_prefix("Google AI ").unwrap_or(raw).into())
}

/// Read only explicitly identified windows. Per-model quota has no period
/// and must never fill a missing Session or Weekly window.
fn language_server_quotas(
    call: impl Fn(&str) -> Option<Value>,
    now: chrono::DateTime<Utc>,
) -> Option<(Option<String>, Vec<crate::models::QuotaWindow>)> {
    let quotas = parse_quota_summary(&call("RetrieveUserQuotaSummary")?, now)?;
    if quotas.is_empty() {
        return None;
    }
    let plan = call("GetUserStatus").as_ref().and_then(parse_plan);
    Some((plan, quotas))
}

/// The login's reading wins over a partial one from the desktop server. When the login cannot be
/// read, the server's windows are still fresh, so they stay on the card and the login's failure
/// becomes a warning; a server-only login without one shows its windows as they are.
fn settle_partial_reading(
    local: Option<(Option<String>, Vec<crate::models::QuotaWindow>)>,
    login: Result<ProviderSnapshot, AntigravityError>,
) -> Result<ProviderSnapshot, AntigravityError> {
    let error = match login {
        Ok(snapshot) => return Ok(snapshot),
        Err(error) => error,
    };
    let Some((plan, quotas)) = local else {
        return Err(error);
    };
    let mut partial = snapshot(plan, quotas);
    if !matches!(error, AntigravityError::NotSignedIn) {
        partial
            .warnings
            .push(format!("Gemini quota pools could not be read. {error}"));
    }
    Ok(partial)
}

fn snapshot(plan: Option<String>, quotas: Vec<crate::models::QuotaWindow>) -> ProviderSnapshot {
    ProviderSnapshot {
        upstream_provider_id: None,
        accounts: None,
        provider_id: "antigravity".into(),
        plan,
        quotas,
        value_metrics: Vec::new(),
        status_metrics: Vec::new(),
        notices: Vec::new(),
        usage_histories: UsageHistories::default(),
        warnings: Vec::new(),
        refreshed_at: Utc::now(),
    }
}

/// The Antigravity CLI: its official install directory, the usual user and Homebrew directories,
/// then absolute `PATH` entries, because GUI launches may not inherit the terminal's `PATH`.
fn cli_path() -> Option<PathBuf> {
    let mut directories = Vec::new();
    #[cfg(windows)]
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        directories.push(PathBuf::from(local).join("agy/bin"));
    }
    #[cfg(unix)]
    {
        if let Some(home) = env::var_os("HOME") {
            directories.push(PathBuf::from(home).join(".local/bin"));
        }
        directories.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    if let Some(path) = env::var_os("PATH") {
        directories.extend(env::split_paths(&path).filter(|path| path.is_absolute()));
    }
    directories
        .into_iter()
        .map(|dir| dir.join(if cfg!(windows) { "agy.exe" } else { "agy" }))
        .find(|path| {
            let Ok(metadata) = path.metadata() else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    return false;
                }
            }
            metadata.is_file()
        })
}

/// Applies OpenQuota's configured proxy override for Antigravity to the `agy` subprocess so
/// GUI launches (which do not inherit interactive shell dotfiles) route `agy usage --json`
/// through the same proxy as the HTTP client.
fn apply_cli_proxy_env(command: &mut std::process::Command, proxy: Option<&str>) {
    const PROXY_VARS: [&str; 7] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "AGY_LLM_GATEWAY_PROXY_URL",
    ];
    match proxy {
        Some(crate::http_client::DIRECT_PROXY) => {
            for var in PROXY_VARS {
                command.env_remove(var);
            }
            command.env("NO_PROXY", "*").env("no_proxy", "*");
        }
        Some(url) if !url.trim().is_empty() => {
            for var in PROXY_VARS {
                command.env(var, url);
            }
            command
                .env("NO_PROXY", "localhost,127.0.0.1,::1")
                .env("no_proxy", "localhost,127.0.0.1,::1");
        }
        _ => {}
    }
}

/// The windows `agy usage --json` reports (Antigravity CLI 1.5.22 or later), or why it gave none.
fn cli_quotas(
    executable: &std::path::Path,
    proxy: Option<&str>,
) -> Result<Vec<crate::models::QuotaWindow>, &'static str> {
    let mut command = background_command(executable.as_os_str());
    command
        .args(["usage", "--json"])
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    apply_cli_proxy_env(&mut command, proxy);
    let output = output_with_timeout(&mut command, Duration::from_secs(30))
        .map_err(|_| "the command did not complete")?;
    if !output.status.success() {
        return Err("the command failed; check the CLI version and sign-in");
    }
    parse_cli_usage(&output.stdout, Utc::now()).ok_or("no readable quota windows")
}

fn has_refresh_source(
    has_credentials: bool,
    local_server_available: impl FnOnce() -> bool,
) -> bool {
    has_credentials || local_server_available()
}

impl crate::providers::UsageProvider for AntigravityProvider {
    fn definition(&self) -> ProviderDefinition {
        definition()
    }

    fn supports_local_usage(&self) -> bool {
        true
    }

    fn refresh_local_usage(
        &self,
    ) -> Option<Result<crate::providers::ScannedUsage, crate::providers::ProviderError>> {
        Some(
            scan_local_usage(&self.storage, Utc::now(), &self.pricing.current()).map_err(|error| {
                crate::providers::ProviderError::from_display(
                    crate::models::ProviderErrorKind::LocalData,
                    error,
                )
            }),
        )
    }

    fn has_local_credentials(&self) -> bool {
        cli_path().is_some()
            || has_refresh_source(auth::has_local_credentials(self.login.as_ref()), || {
                discover().is_some()
            })
    }

    fn refresh(&self) -> Result<ProviderSnapshot, crate::providers::ProviderError> {
        self.refresh_inner().map_err(|error| {
            use crate::models::ProviderErrorKind as Kind;

            let kind = match error {
                AntigravityError::NotSignedIn
                | AntigravityError::AuthExpired
                | AntigravityError::InvalidCredentialData => Kind::Authentication,
                AntigravityError::PermissionDenied(_) => Kind::Permission,
                AntigravityError::CredentialStoreUnreadable => Kind::CredentialStorage,
                AntigravityError::Unavailable | AntigravityError::CertificateFailed(_) => {
                    Kind::Network
                }
                AntigravityError::LocalUsage => Kind::Internal,
            };
            crate::providers::ProviderError::from_display(kind, error)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
    };

    use base64::{engine::general_purpose::STANDARD, Engine};
    use chrono::{DateTime, Duration, TimeZone, Utc};
    use serde_json::{json, Value};
    use tempfile::{tempdir, TempDir};

    use super::{
        access_token_candidates,
        auth::{AccessTokenCache, AntigravityToken, SharedLogin},
        client::AntigravityClient,
        credential_failure, has_refresh_source, language_server_quotas, settle_partial_reading,
        should_refresh_access_token, snapshot, AntigravityError, AntigravityProvider,
    };

    #[test]
    fn a_partial_server_reading_survives_a_login_that_cannot_be_read() {
        let partial = || {
            let (plan, quotas) = language_server_quotas(
                language_server(json!({
                    "RetrieveUserQuotaSummary": {"groups": [{"buckets": [
                        {"bucketId": "3p-weekly", "remainingFraction": 0.5}
                    ]}]}
                })),
                Utc::now(),
            )
            .unwrap();
            Some((plan, quotas))
        };

        let kept = settle_partial_reading(partial(), Err(AntigravityError::AuthExpired)).unwrap();
        assert!(!kept.quotas.is_empty());
        assert_eq!(kept.warnings.len(), 1);
        assert!(kept.warnings[0].contains("sign-in expired"));

        // A server-only login is not a failure worth a warning.
        let server_only =
            settle_partial_reading(partial(), Err(AntigravityError::NotSignedIn)).unwrap();
        assert!(server_only.warnings.is_empty());

        // The login's reading wins, and without a server reading its error stands.
        let login = snapshot(Some("Pro".into()), Vec::new());
        assert_eq!(
            settle_partial_reading(partial(), Ok(login.clone()))
                .unwrap()
                .plan,
            login.plan
        );
        assert!(matches!(
            settle_partial_reading(None, Err(AntigravityError::Unavailable)),
            Err(AntigravityError::Unavailable)
        ));
    }

    fn language_server(responses: Value) -> impl Fn(&str) -> Option<Value> {
        move |method| responses.get(method).cloned()
    }

    #[test]
    fn language_server_never_fills_missing_gemini_windows_from_models() {
        let (plan, quotas) = language_server_quotas(
            language_server(json!({
                "RetrieveUserQuotaSummary": {"groups": [{"buckets": [
                    {"bucketId": "3p-weekly", "remainingFraction": 0.5}
                ]}]},
                "GetUserStatus": {"userStatus": {
                    "userTier": {"name": "Google AI Pro"},
                    "cascadeModelConfigData": {"clientModelConfigs": [
                        {"label": "Gemini 3 Pro", "quotaInfo": {"remainingFraction": 0.75}}
                    ]}
                }}
            })),
            Utc::now(),
        )
        .unwrap();
        assert_eq!(plan.as_deref(), Some("Pro"));
        let ids: Vec<_> = quotas.iter().map(|quota| quota.id.as_str()).collect();
        assert_eq!(ids, ["claudeWeekly"]);
        assert_eq!(quotas[0].used_percent, 50.0);
    }

    #[test]
    fn empty_language_server_summary_falls_back_to_cloud_not_model_quota() {
        assert!(language_server_quotas(
            language_server(json!({
                "RetrieveUserQuotaSummary": {"groups": []},
                "GetUserStatus": {"userStatus": {}},
                "GetCommandModelConfigs": {"clientModelConfigs": [
                    {"label": "Claude Opus", "quotaInfo": {"remainingFraction": 0.25}}
                ]}
            })),
            Utc::now()
        )
        .is_none());
    }

    #[test]
    fn optional_project_discovery_failure_does_not_hide_valid_quota() {
        let snapshot = super::fetch_remote_with(|path, body, _| {
            if path == super::LOAD_CODE_ASSIST_PATH {
                return super::CloudOutcome::Failed(AntigravityError::PermissionDenied(
                    "plan unavailable".into(),
                ));
            }
            assert_eq!(path, super::QUOTA_SUMMARY_PATH);
            assert_eq!(body, json!({}));
            super::CloudOutcome::Ok(json!({"groups": [{"buckets": [
                {"bucketId": "gemini-weekly", "remainingFraction": 0.5}
            ]}]}))
        })
        .unwrap();
        assert_eq!(snapshot.quotas[0].used_percent, 50.0);
        assert!(snapshot.plan.is_none());
    }

    #[test]
    fn remote_quota_uses_cli_client_project_and_only_explicit_windows() {
        let snapshot = super::fetch_remote_with(|path, body, agent| {
            if path == super::LOAD_CODE_ASSIST_PATH {
                assert!(matches!(agent, super::CloudUserAgent::Antigravity));
                return super::CloudOutcome::Ok(
                    json!({"cloudaicompanionProject": "p", "paidTier": {"name": "Pro"}}),
                );
            }
            assert_eq!(path, super::QUOTA_SUMMARY_PATH);
            assert!(matches!(agent, super::CloudUserAgent::Agy));
            assert_eq!(body, json!({"project": "p"}));
            super::CloudOutcome::Ok(json!({"groups": [{"buckets": [
                {"bucketId": "gemini-weekly", "remainingFraction": 0.004}
            ]}]}))
        })
        .unwrap();
        assert_eq!(snapshot.quotas.len(), 1);
        assert_eq!(snapshot.quotas[0].id, "geminiWeekly");
        assert_eq!(snapshot.quotas[0].used_percent, 99.6);
        for value in [
            json!({}),
            json!({"groups": []}),
            json!({"models": {"gemini": {"quotaInfo": {"remainingFraction": 1}}}}),
        ] {
            assert!(super::fetch_remote_with(|path, _, _| {
                assert!(matches!(
                    path,
                    super::LOAD_CODE_ASSIST_PATH | super::QUOTA_SUMMARY_PATH
                ));
                super::CloudOutcome::Ok(value.clone())
            })
            .is_err());
        }
    }

    /// An in-memory shared login: each read takes the next scripted value, the last one staying;
    /// a write replaces them all unless writes fail.
    struct FakeLogin {
        reads: Mutex<Vec<Vec<u8>>>,
        writes: Mutex<Vec<Vec<u8>>>,
        fail_writes: bool,
    }

    impl FakeLogin {
        fn new(reads: Vec<Vec<u8>>, fail_writes: bool) -> Arc<Self> {
            Arc::new(Self {
                reads: Mutex::new(reads),
                writes: Mutex::new(Vec::new()),
                fail_writes,
            })
        }

        fn writes(&self) -> Vec<Vec<u8>> {
            self.writes.lock().unwrap().clone()
        }
    }

    impl SharedLogin for Arc<FakeLogin> {
        fn read(&self) -> Result<Option<Vec<u8>>, String> {
            let mut reads = self.reads.lock().unwrap();
            Ok(match reads.len() {
                0 => None,
                1 => Some(reads[0].clone()),
                _ => Some(reads.remove(0)),
            })
        }

        fn write(
            &self,
            _: super::agy_storage::Source,
            _: &[u8],
            value: &[u8],
        ) -> Result<(), String> {
            if self.fail_writes {
                return Err("The credential store could not be updated.".into());
            }
            self.writes.lock().unwrap().push(value.to_vec());
            *self.reads.lock().unwrap() = vec![value.to_vec()];
            Ok(())
        }
    }

    /// A local stand-in for Cloud Code and Google's token endpoint. Cloud Code accepts only
    /// `accepted`; the token endpoint renews to `renewed`. Every request is recorded as
    /// `<path> <bearer token>`.
    fn fake_google(
        accepted: &'static str,
        renewed: &'static str,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut request = Vec::new();
                let mut chunk = [0_u8; 4096];
                let head_end = loop {
                    let Ok(read) = stream.read(&mut chunk) else {
                        break None;
                    };
                    if read == 0 {
                        break None;
                    }
                    request.extend_from_slice(&chunk[..read]);
                    if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                        break Some(end + 4);
                    }
                };
                let Some(head_end) = head_end else { continue };
                let head = String::from_utf8_lossy(&request[..head_end]).into_owned();
                let header = |name: &str| {
                    head.lines().find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case(name)
                            .then(|| value.trim().to_owned())
                    })
                };
                let length = header("content-length")
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                while request.len() < head_end + length {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&chunk[..read]),
                    }
                }
                let path = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                let bearer = header("authorization")
                    .and_then(|value| value.strip_prefix("Bearer ").map(str::to_owned))
                    .unwrap_or_default();
                recorded.lock().unwrap().push(format!("{path} {bearer}"));
                let (status, body) = if path == "/token" {
                    (
                        200,
                        json!({"access_token": renewed, "expires_in": 3599}).to_string(),
                    )
                } else if bearer != accepted {
                    (401, "{}".to_owned())
                } else if path == super::QUOTA_SUMMARY_PATH {
                    (200, include_str!("fixtures/quota_summary.json").to_owned())
                } else {
                    (200, "{}".to_owned())
                };
                let reason = if status == 200 { "OK" } else { "Unauthorized" };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        (base, requests)
    }

    fn provider(base: &str, login: &Arc<FakeLogin>) -> (AntigravityProvider, TempDir) {
        let directory = tempdir().unwrap();
        let storage = Arc::new(
            crate::storage::Storage::open(&directory.path().join("openquota.db")).unwrap(),
        );
        let pricing =
            Arc::new(crate::pricing::PricingStore::new(directory.path().join("pricing")).unwrap());
        let provider = AntigravityProvider {
            client: AntigravityClient::with_endpoints(
                vec![base.to_owned()],
                format!("{base}/token"),
                std::time::Duration::from_secs(5),
            )
            .unwrap(),
            access_token_cache: AccessTokenCache::new(directory.path().join("auth.json")),
            login: Box::new(login.clone()),
            storage,
            pricing,
        };
        (provider, directory)
    }

    /// agy's shared login, as go-keyring stores it.
    fn agy_login(access: &str, refresh: &str, expiry: DateTime<chrono::FixedOffset>) -> Vec<u8> {
        let json = json!({
            "token": {
                "access_token": access,
                "token_type": "Bearer",
                "refresh_token": refresh,
                "expiry": expiry.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
                "expires_in": 3599
            },
            "auth_method": "oauth",
            "id_token_email": "user@example.com"
        })
        .to_string();
        format!("go-keyring-base64:{}", STANDARD.encode(json)).into_bytes()
    }

    fn decode_login(raw: &[u8]) -> Value {
        let text = std::str::from_utf8(raw).unwrap();
        let encoded = text.strip_prefix("go-keyring-base64:").unwrap();
        serde_json::from_slice(&STANDARD.decode(encoded).unwrap()).unwrap()
    }

    fn offset(hours: i32) -> chrono::FixedOffset {
        chrono::FixedOffset::east_opt(hours * 3_600).unwrap()
    }

    fn token_requests(requests: &Arc<Mutex<Vec<String>>>) -> usize {
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.starts_with("/token "))
            .count()
    }

    #[test]
    fn a_license_denial_reaches_the_card_without_renewing_the_login() {
        let valid = (Utc::now() + Duration::hours(1)).fixed_offset();
        let login = FakeLogin::new(vec![agy_login("current", "refresh", valid)], false);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            for expected in [super::LOAD_CODE_ASSIST_PATH, super::QUOTA_SUMMARY_PATH] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0_u8; 4096];
                let size = stream.read(&mut request).unwrap();
                assert!(String::from_utf8_lossy(&request[..size]).contains(expected));
                let (status, body) = if expected == super::LOAD_CODE_ASSIST_PATH {
                    (200, "{}")
                } else {
                    (
                        403,
                        r#"{"error":{"status":"PERMISSION_DENIED","details":[{"reason":"SUBSCRIPTION_REQUIRED"}],"message":"You do not have a valid license of this product. (#3501)"}}"#,
                    )
                };
                write!(stream, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let (provider, _dir) = provider(&base, &login);
        let error = provider.refresh_from_login().unwrap_err();
        assert!(matches!(error, AntigravityError::PermissionDenied(_)));
        assert!(error.to_string().contains("SUBSCRIPTION_REQUIRED"));
        assert!(error.to_string().contains("(#3501)"));
        assert!(login.writes().is_empty());
        server.join().unwrap();
    }

    #[test]
    fn renewal_is_written_back_in_the_shared_login_format() {
        let (base, requests) = fake_google("renewed", "renewed");
        let expired = (Utc::now() - Duration::hours(1)).with_timezone(&offset(8));
        let login = FakeLogin::new(vec![agy_login("expired", "refresh", expired)], false);
        let (provider, directory) = provider(&base, &login);

        let before = Utc::now();
        provider.refresh_from_login().unwrap();

        assert_eq!(token_requests(&requests), 1);
        let writes = login.writes();
        assert_eq!(writes.len(), 1);
        assert!(writes[0].starts_with(b"go-keyring-base64:"));
        let mut saved = decode_login(&writes[0]);
        let expiry = saved["token"]["expiry"].as_str().unwrap().to_owned();
        let parsed = DateTime::parse_from_rfc3339(&expiry).unwrap();
        assert_eq!(parsed.offset(), &offset(8));
        assert!(parsed.to_utc() >= before + Duration::seconds(3_599));
        assert!(parsed.to_utc() <= Utc::now() + Duration::seconds(3_599));
        saved["token"]["expiry"] = json!("<expiry>");
        assert_eq!(
            saved,
            json!({
                "token": {
                    "access_token": "renewed",
                    "token_type": "Bearer",
                    "refresh_token": "refresh",
                    "expiry": "<expiry>",
                    "expires_in": 3599
                },
                "auth_method": "oauth",
                "id_token_email": "user@example.com"
            })
        );
        let cache = AccessTokenCache::new(directory.path().join("auth.json"));
        assert_eq!(
            cache.load(Some("refresh"), Utc::now()).as_deref(),
            Some("renewed")
        );
    }

    #[test]
    fn renewal_never_overwrites_a_different_sign_in() {
        let (base, requests) = fake_google("renewed", "renewed");
        let expired = (Utc::now() - Duration::hours(1)).fixed_offset();
        let other = agy_login("other-access", "other-refresh", expired);
        let login = FakeLogin::new(
            vec![agy_login("expired", "refresh", expired), other.clone()],
            false,
        );
        let (provider, _directory) = provider(&base, &login);

        provider.refresh_from_login().unwrap();

        assert_eq!(token_requests(&requests), 1);
        assert!(login.writes().is_empty());
        assert_eq!(login.read().unwrap(), Some(other));
    }

    #[test]
    fn renewal_never_overwrites_a_newer_token() {
        let (base, requests) = fake_google("renewed", "renewed");
        let expired = (Utc::now() - Duration::hours(1)).fixed_offset();
        let newer = agy_login(
            "newer-access",
            "refresh",
            (Utc::now() + Duration::hours(2)).fixed_offset(),
        );
        let login = FakeLogin::new(
            vec![agy_login("expired", "refresh", expired), newer.clone()],
            false,
        );
        let (provider, _directory) = provider(&base, &login);

        provider.refresh_from_login().unwrap();

        assert_eq!(token_requests(&requests), 1);
        assert!(login.writes().is_empty());
        assert_eq!(login.read().unwrap(), Some(newer));
    }

    #[test]
    fn rejected_token_is_replaced_by_one_renewed_elsewhere_without_renewing() {
        let (base, requests) = fake_google("renewed-by-agy", "unused");
        let valid = (Utc::now() + Duration::minutes(30)).fixed_offset();
        let login = FakeLogin::new(
            vec![
                agy_login("revoked", "refresh", valid),
                agy_login("renewed-by-agy", "refresh", valid),
            ],
            false,
        );
        let (provider, _directory) = provider(&base, &login);

        let snapshot = provider.refresh_from_login().unwrap();

        assert!(!snapshot.quotas.is_empty());
        assert_eq!(token_requests(&requests), 0);
        assert!(login.writes().is_empty());
        let requests = requests.lock().unwrap();
        assert!(requests.iter().any(|request| request.ends_with(" revoked")));
        assert!(requests
            .iter()
            .any(|request| request.ends_with(" renewed-by-agy")));
    }

    #[test]
    fn failed_write_back_keeps_the_quota_and_the_private_cache() {
        let (base, requests) = fake_google("renewed", "renewed");
        let expired = (Utc::now() - Duration::hours(1)).fixed_offset();
        let original = agy_login("expired", "refresh", expired);
        let login = FakeLogin::new(vec![original.clone()], true);
        let (provider, directory) = provider(&base, &login);

        let snapshot = provider.refresh_from_login().unwrap();

        assert!(!snapshot.quotas.is_empty());
        assert_eq!(token_requests(&requests), 1);
        assert_eq!(login.read().unwrap(), Some(original));
        let cache = AccessTokenCache::new(directory.path().join("auth.json"));
        assert_eq!(
            cache.load(Some("refresh"), Utc::now()).as_deref(),
            Some("renewed")
        );
    }

    #[test]
    fn keychain_access_token_precedes_a_distinct_cached_token() {
        let now = Utc.with_ymd_and_hms(2026, 7, 18, 12, 0, 0).unwrap();
        let source = AntigravityToken {
            access_token: Some("keychain-access".into()),
            refresh_token: Some("refresh".into()),
            expiry: Some(now + Duration::hours(1)),
        };

        let (candidates, expired) =
            access_token_candidates(&source, Some("cached-access".into()), now);
        assert_eq!(candidates, ["keychain-access", "cached-access"]);
        assert!(!expired);

        let (deduplicated, _) =
            access_token_candidates(&source, Some("keychain-access".into()), now);
        assert_eq!(deduplicated, ["keychain-access"]);
    }

    #[test]
    fn expiring_keychain_tokens_are_skipped_but_count_as_auth_evidence() {
        let now = Utc.with_ymd_and_hms(2026, 7, 18, 12, 0, 0).unwrap();
        let source = AntigravityToken {
            access_token: Some("expiring".into()),
            refresh_token: Some("refresh".into()),
            expiry: Some(now + Duration::seconds(30)),
        };

        let (candidates, expired) = access_token_candidates(&source, None, now);
        assert!(candidates.is_empty());
        assert!(expired);
    }

    #[test]
    fn refresh_and_terminal_error_decisions_preserve_auth_network_distinction() {
        assert!(!should_refresh_access_token(false, true, true));
        assert!(should_refresh_access_token(true, true, true));
        assert!(should_refresh_access_token(false, false, true));
        assert!(!should_refresh_access_token(true, true, false));

        assert!(matches!(
            credential_failure(true, false, true),
            AntigravityError::AuthExpired
        ));
        assert!(matches!(
            credential_failure(false, true, true),
            AntigravityError::Unavailable
        ));
        assert!(matches!(
            credential_failure(false, false, false),
            AntigravityError::NotSignedIn
        ));
    }

    #[test]
    fn running_language_server_is_a_refresh_source_without_credentials() {
        assert!(has_refresh_source(false, || true));
        assert!(!has_refresh_source(false, || false));
    }

    #[test]
    fn credentials_skip_language_server_discovery() {
        let discovery_called = Cell::new(false);

        assert!(has_refresh_source(true, || {
            discovery_called.set(true);
            false
        }));
        assert!(!discovery_called.get());
    }

    #[test]
    fn summary_failure_does_not_replace_usage_with_legacy_model_defaults() {
        use std::{
            net::TcpListener,
            time::{Duration as StdDuration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = thread::spawn(move || {
            let deadline = Instant::now() + StdDuration::from_secs(2);
            let mut requests = 0;
            while Instant::now() < deadline {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(StdDuration::from_millis(5));
                    continue;
                };
                stream
                    .set_read_timeout(Some(StdDuration::from_secs(1)))
                    .unwrap();
                let mut request = [0; 4096];
                let _ = stream.read(&mut request);
                requests += 1;
                let head = String::from_utf8_lossy(&request);
                let (status, body) = if head.contains(super::QUOTA_SUMMARY_PATH) {
                    (503, "{}")
                } else {
                    (
                        200,
                        r#"{"models":{"gemini":{"displayName":"Gemini","quotaInfo":{"remainingFraction":1}}}}"#,
                    )
                };
                let _ = stream.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
            requests
        });
        let login = FakeLogin::new(vec![], false);
        let (provider, _dir) = provider(&base, &login);
        assert!(matches!(
            provider.fetch_remote("test"),
            Err(AntigravityError::Unavailable)
        ));
        assert_eq!(server.join().unwrap(), 2);
    }

    #[test]
    fn cli_proxy_env_applies_configured_proxy_and_direct_override() {
        use std::collections::BTreeMap;

        let env_map = |proxy: Option<&str>| -> BTreeMap<String, Option<String>> {
            let mut command = std::process::Command::new("agy");
            super::apply_cli_proxy_env(&mut command, proxy);
            command
                .get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|val| val.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        };

        let proxied = env_map(Some("http://127.0.0.1:8787"));
        assert_eq!(
            proxied.get("AGY_LLM_GATEWAY_PROXY_URL"),
            Some(&Some("http://127.0.0.1:8787".to_owned()))
        );
        assert_eq!(
            proxied.get("HTTPS_PROXY"),
            Some(&Some("http://127.0.0.1:8787".to_owned()))
        );
        assert_eq!(
            proxied.get("HTTP_PROXY"),
            Some(&Some("http://127.0.0.1:8787".to_owned()))
        );
        assert_eq!(
            proxied.get("NO_PROXY"),
            Some(&Some("localhost,127.0.0.1,::1".to_owned()))
        );

        let direct = env_map(Some(crate::http_client::DIRECT_PROXY));
        assert_eq!(direct.get("AGY_LLM_GATEWAY_PROXY_URL"), Some(&None));
        assert_eq!(direct.get("HTTPS_PROXY"), Some(&None));
        assert_eq!(direct.get("NO_PROXY"), Some(&Some("*".to_owned())));

        assert!(env_map(None).is_empty());
    }
}
