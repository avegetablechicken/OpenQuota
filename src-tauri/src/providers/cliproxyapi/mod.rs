//! CLIProxyAPI servers, each configured once and shown as one card per upstream: Codex, Claude,
//! Antigravity and Grok. A card lists the server's enabled credentials of its upstream, each
//! read as the upstream's official provider reads its own accounts, through requests CLIProxyAPI
//! sends as the credential (`relay`). CLIProxyAPI needs no usage mapper of its own.
//!
//! What every connection that reads upstream accounts shares is in
//! [`crate::providers::upstream_accounts`]; each upstream's relayed reading is its official
//! provider's `relayed` module.

mod client;
mod config;

#[cfg(test)]
mod tests;

pub use config::{CliProxyApiConfigInput, CliProxyApiConfigOutcome, CliProxyApiConfigState};

use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use chrono::{DateTime, Utc};
use zeroize::Zeroizing;

use crate::models::{
    AccountSnapshot, ProviderDefinition, ProviderLink, ProviderNotice, ProviderNoticeTone,
    ProviderSnapshot, ResetClaimOutcome, ResetCreditKind, UsageHistories, UsageHistory,
};
use crate::providers::{
    antigravity, claude, codex, grok,
    relay::{Reading, ReadingError, UpstreamRequest},
    upstream_accounts::{self, Upstream},
    CacheIdentity, ProviderError, UsageProvider,
};

use client::{CliProxyApiError, Credential, ManagementClient};
use config::{connection_for_save, SecretStore, StoredServer, SystemStore};

pub const FAMILY: &str = "cliproxyapi";
/// How many CLIProxyAPI servers OpenQuota can show at once.
const SERVER_SLOTS: usize = 4;
/// How many credentials a refresh reads at once: a Codex idle-window confirmation waits a second.
const RELAYS_AT_ONCE: usize = 4;
const CACHE_KEY: &str = "cliproxyapi-v1";
const SIGN_IN_AGAIN: &str =
    "The upstream refused this credential. Sign in to it again in CLIProxyAPI.";

/// The card of `upstream` on server `server` (from 1): `cliproxyapi@codex`, then
/// `cliproxyapi@codex-2` and so on.
pub fn provider_id(server: usize, upstream: Upstream) -> String {
    if server <= 1 {
        format!("{FAMILY}@{}", upstream.provider_id())
    } else {
        format!("{FAMILY}@{}-{server}", upstream.provider_id())
    }
}

/// The server and upstream a CLIProxyAPI card's id names.
pub fn parse_provider_id(id: &str) -> Option<(usize, Upstream)> {
    let rest = id.strip_prefix(FAMILY)?.strip_prefix('@')?;
    let (upstream, server) = match rest.split_once('-') {
        Some((upstream, number)) => {
            let number: usize = number.parse().ok()?;
            if number < 2 {
                return None;
            }
            (upstream, number)
        }
        None => (rest, 1),
    };
    let upstream = Upstream::from_provider_id(upstream)?;
    (server <= SERVER_SLOTS && provider_id(server, upstream) == id).then_some((server, upstream))
}

/// Whether a provider id is a CLIProxyAPI card's.
/// For a CLIProxyAPI card, the card its server's name is saved under, and the upstream the card
/// shows. A server is named once, as one dashboard card; its upstream cards add their upstream.
pub fn named_by(id: &str) -> Option<(String, Upstream)> {
    let (server, upstream) = parse_provider_id(id)?;
    Some((provider_id(server, Upstream::Codex), upstream))
}

pub fn is_provider(id: &str) -> bool {
    parse_provider_id(id).is_some()
}

/// A credential's own name within its card's account name, which names the server's kind and
/// upstream first: `CLIProxyAPI · Codex · work@example.test`.
pub fn account_label(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("CLIProxyAPI · ")?;
    Upstream::ALL
        .into_iter()
        .find_map(|upstream| rest.strip_prefix(upstream.label())?.strip_prefix(" · "))
}

fn display_name(server: usize, upstream: Upstream) -> String {
    if server <= 1 {
        format!("CLIProxyAPI · {upstream}")
    } else {
        format!("CLIProxyAPI {server} · {upstream}")
    }
}

/// Whether a card of `upstream` defines the metric `suffix`: what the upstream's official
/// reading reports. Grok's official reading names only a weekly period.
fn defines(upstream: Upstream, suffix: &str) -> bool {
    upstream_accounts::upstream_reports(upstream, suffix)
        && !(upstream == Upstream::Grok && suffix == "monthly")
}

pub(crate) fn definition(
    provider_id: &str,
    display_name: &str,
    upstream: Upstream,
) -> ProviderDefinition {
    let mut definition = upstream_accounts::definition(provider_id, display_name, "CP", |suffix| {
        defines(upstream, suffix)
    });
    let prefix = format!("{provider_id}.");
    for metric in &mut definition.metrics {
        let suffix = metric.id.strip_prefix(&prefix).unwrap_or_default();
        let (enabled, section, pinned) = upstream_accounts::upstream_layout(upstream, suffix);
        metric.default_enabled = enabled;
        metric.default_section = section;
        metric.default_pinned = pinned;
    }
    definition
}

/// One server slot, shared by its upstreams' cards.
struct Server {
    number: usize,
    marker: PathBuf,
    configured: AtomicBool,
    /// The server's normalized root address, mirrored in the marker so active-configuration
    /// detection never touches the credential store.
    address: Mutex<Option<String>>,
    /// Moves on with each save and removal, so a reading of the old connection is not kept for
    /// the new one.
    generation: AtomicU64,
    store: Arc<dyn SecretStore>,
    http: Mutex<Option<crate::http_client::ProviderClient>>,
}

impl Server {
    fn account(&self) -> String {
        if self.number <= 1 {
            "server".into()
        } else {
            format!("server@{}", self.number)
        }
    }

    /// The card whose proxy every request to this server uses: proxies are per server.
    fn lead_provider_id(&self) -> String {
        provider_id(self.number, Upstream::Codex)
    }

    fn provider_ids(&self) -> Vec<String> {
        Upstream::ALL
            .into_iter()
            .map(|upstream| provider_id(self.number, upstream))
            .collect()
    }

    fn cached_address(&self) -> Option<String> {
        if !self.configured.load(Ordering::SeqCst) {
            return None;
        }
        self.address.lock().ok().and_then(|cached| cached.clone())
    }

    fn remember_address(&self, address: &str) {
        let Ok(mut cached) = self.address.lock() else {
            return;
        };
        if cached.is_some() || !self.configured.load(Ordering::SeqCst) {
            return;
        }
        if self.write_marker(address).is_ok() {
            *cached = Some(address.to_owned());
        }
    }

    fn load(&self) -> Result<Option<StoredServer>, CliProxyApiError> {
        let Some(bytes) = self
            .store
            .read(&self.account())
            .map_err(|_| CliProxyApiError::CredentialStorage)?
        else {
            return Ok(None);
        };
        let bytes = Zeroizing::new(bytes);
        let server: StoredServer =
            serde_json::from_slice(&bytes).map_err(|_| CliProxyApiError::CredentialStorage)?;
        self.remember_address(&server.address);
        Ok(Some(server))
    }

    fn save(&self, server: &StoredServer) -> Result<(), CliProxyApiError> {
        let bytes = Zeroizing::new(
            serde_json::to_vec(server).map_err(|_| CliProxyApiError::CredentialStorage)?,
        );
        self.store
            .write(&self.account(), bytes.as_slice())
            .map_err(|_| CliProxyApiError::CredentialStorage)?;
        self.set_configured(Some(&server.address))
    }

    fn delete(&self) -> Result<(), CliProxyApiError> {
        self.store
            .delete(&self.account())
            .map_err(|_| CliProxyApiError::CredentialStorage)?;
        self.set_configured(None)
    }

    fn write_marker(&self, address: &str) -> Result<(), CliProxyApiError> {
        let parent = self
            .marker
            .parent()
            .ok_or(CliProxyApiError::CredentialStorage)?;
        fs::create_dir_all(parent).map_err(|_| CliProxyApiError::CredentialStorage)?;
        let contents = if address.is_empty() {
            "configured".to_owned()
        } else {
            format!("configured\n{address}")
        };
        fs::write(&self.marker, contents).map_err(|_| CliProxyApiError::CredentialStorage)
    }

    fn set_configured(&self, address: Option<&str>) -> Result<(), CliProxyApiError> {
        let mut cached = self
            .address
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(address) = address {
            self.write_marker(address)?;
        } else {
            match fs::remove_file(&self.marker) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(CliProxyApiError::CredentialStorage),
            }
        }
        *cached = address.map(str::to_owned);
        self.configured.store(address.is_some(), Ordering::SeqCst);
        Ok(())
    }

    fn client(&self, server: &StoredServer) -> Result<ManagementClient, CliProxyApiError> {
        let mut http = self
            .http
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if http.is_none() {
            *http = Some(
                ManagementClient::http(&self.lead_provider_id())
                    .map_err(|_| CliProxyApiError::ConnectionFailed)?,
            );
        }
        let http = http.as_ref().expect("the client was just set");
        ManagementClient::new(http, &server.address, &server.key)
    }
}

/// An upstream's card on one server.
pub struct CliProxyApiProvider {
    server: Arc<Server>,
    upstream: Upstream,
    provider_id: String,
    display_name: String,
    /// Each credential's last successful reading, by account id, with the server generation it
    /// was read in. A failed reading keeps it on the card.
    last_readings: Mutex<HashMap<String, (u64, ProviderSnapshot)>>,
    codex_claims: codex::reset_claim::ResetClaims,
    claude_claims: claude::reset_claim::ResetClaims,
}

impl CliProxyApiProvider {
    fn configured(&self) -> bool {
        self.server.configured.load(Ordering::SeqCst)
    }

    fn refresh_snapshot(&self) -> Result<ProviderSnapshot, CliProxyApiError> {
        let generation = self.server.generation.load(Ordering::SeqCst);
        let stored = self.server.load()?.ok_or(CliProxyApiError::MissingConfig)?;
        let client = self.server.client(&stored)?;
        let credentials = client.credentials(self.upstream)?;
        let now = Utc::now();
        // A pool of readers takes the next credential as each finishes, so one slow credential
        // holds up only its own slot.
        let next = AtomicUsize::new(0);
        let readings: Vec<Mutex<Option<Result<Reading, ReadingError>>>> =
            credentials.iter().map(|_| Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            let readers: Vec<_> = (0..RELAYS_AT_ONCE.min(credentials.len()))
                .map(|_| {
                    scope.spawn(|| loop {
                        let index = next.fetch_add(1, Ordering::SeqCst);
                        let Some(credential) = credentials.get(index) else {
                            break;
                        };
                        let send = |request: &UpstreamRequest| {
                            client.relay(&credential.auth_index, request)
                        };
                        let reading = relayed_reading(self.upstream, &send, credential, now);
                        if let Ok(mut slot) = readings[index].lock() {
                            *slot = Some(reading);
                        }
                    })
                })
                .collect();
            // A reader that panicked leaves its credential without a reading; joining here keeps
            // the panic from reaching the scope.
            for reader in readers {
                let _ = reader.join();
            }
        });
        let accounts: Vec<_> = credentials
            .iter()
            .zip(readings)
            .map(|(credential, reading)| {
                let reading = reading.into_inner().ok().flatten().unwrap_or_else(|| {
                    Err(ReadingError::Failed(
                        "The credential's reading stopped unexpectedly.".into(),
                    ))
                });
                self.account(credential, reading, generation, now)
            })
            .collect();
        if let Ok(mut last) = self.last_readings.lock() {
            // Credentials no longer listed lose their kept reading, as do older connections'.
            last.retain(|id, (kept, _)| {
                *kept == generation && accounts.iter().any(|account| &account.id == id)
            });
        }
        let empty = accounts.is_empty();
        let mut snapshot = upstream_accounts::connection_snapshot(
            &self.provider_id,
            accounts,
            UsageHistory::default(),
        );
        snapshot.upstream_provider_id = Some(self.upstream.provider_id().into());
        if empty {
            snapshot.notices.push(ProviderNotice {
                id: "cliproxyapi-no-credentials".into(),
                title: "No enabled credentials".into(),
                message: format!(
                    "This CLIProxyAPI server has no enabled {} credentials.",
                    self.upstream
                ),
                tone: ProviderNoticeTone::Warning,
            });
        }
        Ok(snapshot)
    }

    /// A credential's card: its fresh reading, else its last one with why this one failed. A
    /// credential CLIProxyAPI cannot use now says why, even when its usage was read.
    fn account(
        &self,
        credential: &Credential,
        reading: Result<Reading, ReadingError>,
        generation: u64,
        now: DateTime<Utc>,
    ) -> AccountSnapshot {
        let id = account_id(&credential.auth_index);
        let mut snapshot = match reading {
            Ok(reading) => {
                let snapshot = self.reading_snapshot(reading, credential, now);
                if let Ok(mut last) = self.last_readings.lock() {
                    if self.server.generation.load(Ordering::SeqCst) == generation {
                        last.insert(id.clone(), (generation, snapshot.clone()));
                    }
                }
                snapshot
            }
            Err(error) => {
                let message = match error {
                    ReadingError::SignInAgain => SIGN_IN_AGAIN.to_owned(),
                    ReadingError::Failed(message) => message,
                };
                let kept = self.last_readings.lock().ok().and_then(|last| {
                    last.get(&id)
                        .filter(|(kept, _)| *kept == generation)
                        .map(|(_, snapshot)| snapshot.clone())
                });
                let mut snapshot = kept.unwrap_or_else(|| {
                    let mut empty =
                        upstream_accounts::empty_snapshot(&self.provider_id, Vec::new());
                    empty.upstream_provider_id = Some(self.upstream.provider_id().into());
                    empty.plan = credential.plan.clone();
                    empty.refreshed_at = now;
                    empty
                });
                snapshot.warnings.push(message);
                snapshot
            }
        };
        if let Some(message) = &credential.status_message {
            snapshot.warnings.insert(
                0,
                format!("CLIProxyAPI cannot use this credential now: {message}"),
            );
        }
        AccountSnapshot {
            id,
            name: format!("CLIProxyAPI · {} · {}", self.upstream, credential.name),
            snapshot,
        }
    }

    /// Claims a reset credit of the credential whose card is `account`, with the upstream's
    /// official claims, sent through CLIProxyAPI.
    fn claim_reset(
        &self,
        account: &str,
        expiry: Option<DateTime<Utc>>,
        kind: Option<ResetCreditKind>,
        redeem_request_id: &str,
    ) -> ResetClaimOutcome {
        let Ok(Some(stored)) = self.server.load() else {
            return ResetClaimOutcome::Failed;
        };
        let Ok(client) = self.server.client(&stored) else {
            return ResetClaimOutcome::Failed;
        };
        let Ok(credentials) = client.credentials(self.upstream) else {
            return ResetClaimOutcome::Failed;
        };
        let Some(credential) = credentials
            .iter()
            .find(|credential| account_id(&credential.auth_index) == account)
        else {
            crate::app_error!(
                "provider:cliproxyapi",
                "reset claim credential is no longer listed"
            );
            return ResetClaimOutcome::Failed;
        };
        let send = |request: &UpstreamRequest| client.relay(&credential.auth_index, request);
        match (self.upstream, expiry) {
            (Upstream::Codex, Some(expiry)) => codex::relayed::claim_reset(
                &self.codex_claims,
                &send,
                account,
                credential.chatgpt_account_id.as_deref(),
                expiry,
                redeem_request_id,
            ),
            (Upstream::Claude, _) => claude::relayed::claim_reset(
                &self.claude_claims,
                &send,
                account,
                expiry,
                kind,
                redeem_request_id,
            ),
            _ => ResetClaimOutcome::Failed,
        }
    }

    fn reading_snapshot(
        &self,
        reading: Reading,
        credential: &Credential,
        now: DateTime<Utc>,
    ) -> ProviderSnapshot {
        let mut value_metrics = reading.value_metrics;
        // Reset credits are claimed through CLIProxyAPI as the official provider claims them, so
        // the official reading's offer stands.
        let account = account_id(&credential.auth_index);
        match self.upstream {
            Upstream::Codex => {
                upstream_accounts::upstream_codex_resets(&mut value_metrics, &account)
            }
            Upstream::Claude => {
                upstream_accounts::upstream_claude_resets(&mut value_metrics, &account)
            }
            Upstream::Antigravity | Upstream::Grok => value_metrics.clear(),
        }
        ProviderSnapshot {
            upstream_provider_id: Some(self.upstream.provider_id().into()),
            accounts: None,
            provider_id: self.provider_id.clone(),
            plan: reading.plan.or_else(|| credential.plan.clone()),
            quotas: upstream_accounts::normalize_refreshed_quotas(
                self.upstream,
                reading.quotas,
                now,
            ),
            value_metrics,
            status_metrics: Vec::new(),
            notices: Vec::new(),
            usage_histories: UsageHistories::account(UsageHistory::default()),
            warnings: Vec::new(),
            refreshed_at: now,
        }
    }
}

/// A credential's reading, asked of its upstream as the official provider asks.
fn relayed_reading(
    upstream: Upstream,
    send: crate::providers::relay::RelaySend<'_>,
    credential: &Credential,
    now: DateTime<Utc>,
) -> Result<Reading, ReadingError> {
    match upstream {
        Upstream::Codex => {
            codex::relayed::reading(send, credential.chatgpt_account_id.as_deref(), now)
        }
        Upstream::Claude => claude::relayed::reading(send, now),
        Upstream::Antigravity => antigravity::relayed::reading(send),
        Upstream::Grok => grok::relayed::reading(send),
    }
}

/// A stable card id for a credential, by its `auth_index`.
fn account_id(auth_index: &str) -> String {
    crate::hashing::sha256_hex(auth_index.trim().as_bytes())[..16].to_owned()
}

impl UsageProvider for CliProxyApiProvider {
    fn definition(&self) -> ProviderDefinition {
        definition(&self.provider_id, &self.display_name, self.upstream)
    }

    /// Claims through CLIProxyAPI for the credential card the credit names.
    fn claim_reset_credit(
        &self,
        claim: &crate::providers::ResetCreditClaim,
    ) -> Option<ResetClaimOutcome> {
        let Some(account) = claim.account.as_deref() else {
            return Some(ResetClaimOutcome::Failed);
        };
        Some(self.claim_reset(account, claim.expires_at, claim.kind, &claim.request_id))
    }

    fn has_local_credentials(&self) -> bool {
        self.configured()
    }

    fn supports_account_names(&self) -> bool {
        self.configured()
    }

    fn account_identity(&self) -> Option<&str> {
        self.configured().then_some(self.provider_id.as_str())
    }

    fn display_name(&self) -> String {
        self.display_name.clone()
    }

    fn cache_identity(&self) -> CacheIdentity<'_> {
        CacheIdentity::Resolved(if self.configured() {
            CACHE_KEY
        } else {
            "cliproxyapi-unconfigured"
        })
    }

    fn supports_connection_configuration(&self) -> bool {
        true
    }

    /// A card's upstream never changes; it is its Track once the server is configured.
    fn upstream_provider_id(&self) -> Option<&'static str> {
        self.configured().then_some(self.upstream.provider_id())
    }

    fn unofficial_route(&self) -> Option<super::UnofficialRoute> {
        self.server
            .cached_address()
            .map(|base_url| super::UnofficialRoute {
                kind: super::UnofficialConnectionKind::CliProxyApi,
                upstream: Some(self.upstream),
                base_url,
                named_provider: None,
            })
    }

    fn dynamic_links(&self) -> Option<Vec<ProviderLink>> {
        let links = self
            .server
            .cached_address()
            .and_then(|address| {
                let url = format!("{}/management.html", address.trim_end_matches('/'));
                ProviderLink::new("Dashboard", &url).visible()
            })
            .into_iter()
            .collect();
        Some(links)
    }

    fn refresh(&self) -> Result<ProviderSnapshot, ProviderError> {
        Ok(self.refresh_snapshot()?)
    }
}

/// Every CLIProxyAPI server slot and its upstreams' cards.
pub struct CliProxyApiProviders {
    servers: Vec<Arc<Server>>,
    providers: Vec<Arc<CliProxyApiProvider>>,
}

impl CliProxyApiProviders {
    pub fn new(marker_directory: PathBuf) -> Self {
        Self::with_store(marker_directory, Arc::new(SystemStore))
    }

    pub(crate) fn with_store(marker_directory: PathBuf, store: Arc<dyn SecretStore>) -> Self {
        let servers: Vec<Arc<Server>> = (1..=SERVER_SLOTS)
            .map(|number| {
                let name = if number == 1 {
                    "server".to_owned()
                } else {
                    format!("server@{number}")
                };
                let marker = marker_directory.join(format!("{name}.configured"));
                let configured = marker.is_file();
                let address = configured
                    .then(|| fs::read_to_string(&marker).ok())
                    .flatten()
                    .and_then(|contents| {
                        contents
                            .lines()
                            .nth(1)
                            .map(str::trim)
                            .filter(|line| !line.is_empty())
                            .map(str::to_owned)
                    });
                Arc::new(Server {
                    number,
                    configured: AtomicBool::new(configured),
                    address: Mutex::new(address),
                    marker,
                    generation: AtomicU64::new(0),
                    store: store.clone(),
                    http: Mutex::new(None),
                })
            })
            .collect();
        let providers = servers
            .iter()
            .flat_map(|server| {
                Upstream::ALL.into_iter().map(|upstream| {
                    Arc::new(CliProxyApiProvider {
                        server: server.clone(),
                        upstream,
                        provider_id: provider_id(server.number, upstream),
                        display_name: display_name(server.number, upstream),
                        last_readings: Mutex::new(HashMap::new()),
                        codex_claims: Default::default(),
                        claude_claims: Default::default(),
                    })
                })
            })
            .collect();
        Self { servers, providers }
    }

    pub fn runtimes(&self) -> Vec<Arc<dyn UsageProvider>> {
        self.providers
            .iter()
            .cloned()
            .map(|provider| provider as Arc<dyn UsageProvider>)
            .collect()
    }

    fn server(&self, provider_id: &str) -> Result<&Arc<Server>, ProviderError> {
        let (number, _) = parse_provider_id(provider_id).ok_or_else(|| {
            ProviderError::new(
                crate::models::ProviderErrorKind::Internal,
                "Unknown CLIProxyAPI provider.",
            )
        })?;
        Ok(&self.servers[number - 1])
    }

    /// Every card of the server `provider_id` belongs to, which a change to its connection
    /// changes together.
    pub fn server_provider_ids(&self, provider_id: &str) -> Result<Vec<String>, ProviderError> {
        Ok(self.server(provider_id)?.provider_ids())
    }

    pub fn config_state(&self, provider_id: &str) -> Result<CliProxyApiConfigState, ProviderError> {
        Ok(self
            .server(provider_id)?
            .load()?
            .map(|server| server.state())
            .unwrap_or_default())
    }

    /// Saves the server's connection once for all its upstreams: there is one item to write, so
    /// a failed save leaves nothing half-configured.
    pub fn save_config(
        &self,
        provider_id: &str,
        input: CliProxyApiConfigInput,
    ) -> Result<CliProxyApiConfigState, ProviderError> {
        let server = self.server(provider_id)?;
        let saved = server.load()?;
        let mut others = Vec::new();
        for other in &self.servers {
            if other.number == server.number || !other.configured.load(Ordering::SeqCst) {
                continue;
            }
            if let Some(stored) = other.load()? {
                others.push(stored);
            }
        }
        let stored = connection_for_save(&input, saved.as_ref(), &others)?;
        server.save(&stored)?;
        self.forget_readings(server.number);
        Ok(stored.state())
    }

    pub fn delete_config(
        &self,
        provider_id: &str,
    ) -> Result<CliProxyApiConfigState, ProviderError> {
        let server = self.server(provider_id)?;
        server.delete()?;
        self.forget_readings(server.number);
        Ok(CliProxyApiConfigState::default())
    }

    fn forget_readings(&self, server: usize) {
        for provider in &self.providers {
            if provider.server.number == server {
                if let Ok(mut last) = provider.last_readings.lock() {
                    last.clear();
                }
            }
        }
    }
}
