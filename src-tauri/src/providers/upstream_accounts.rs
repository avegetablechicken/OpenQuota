//! What every unofficial provider that reads a set of upstream accounts shares, whichever server
//! manages them: the upstreams, the metrics a connection defines and each upstream reports, an
//! upstream's default layout, the quotas of a fresh reading, and the connection snapshot that
//! lists one card per account.
//!
//! Nothing here knows how the accounts are reached. Sub2API's administrator track and
//! CLIProxyAPI's credentials both run through it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::models::{
    AccountSnapshot, MetricDefinition, MetricSection, ProviderDefinition, ProviderSnapshot,
    QuotaWindow, UsageHistories, UsageHistory, UsagePeriodSelection, ValueMetric,
};

/// The upstream service whose accounts a connection reads.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Upstream {
    #[default]
    Codex,
    Claude,
    Antigravity,
    Grok,
}

impl Upstream {
    pub const ALL: [Self; 4] = [Self::Codex, Self::Claude, Self::Antigravity, Self::Grok];

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
            Self::Grok => "Grok",
        }
    }

    /// The official provider's id, which also names the upstream's mark.
    pub fn provider_id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
            Self::Grok => "grok",
        }
    }

    pub fn from_provider_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|upstream| upstream.provider_id() == id)
    }
}

impl std::fmt::Display for Upstream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label())
    }
}

/// Maps a connection metric to the official upstream metric that owns its saved star.
pub(crate) fn official_metric_id(official_provider_id: &str, metric_id: &str) -> Option<String> {
    let (_, suffix) = metric_id.split_once('.')?;
    let official_suffix = match (official_provider_id, suffix) {
        ("antigravity", "session") => "geminiPro",
        ("antigravity", "weekly") => "geminiWeekly",
        ("codex", "extra") => "credits",
        ("grok", "extra") => "payAsYouGo",
        _ => suffix,
    };
    Some(format!("{official_provider_id}.{official_suffix}"))
}

/// Every metric suffix a connection can define, in their canonical order.
pub(crate) const METRIC_SUFFIXES: &[&str] = &[
    "session",
    "daily",
    "weekly",
    "monthly",
    "sonnet",
    "fable",
    "claude",
    "claudeWeekly",
    "extra",
    "spark",
    "sparkWeekly",
    "trend",
    "rateLimitResets",
    "today",
    "yesterday",
    "last30",
];

/// The source id of an upstream account's reset credits, claimed through the connection that
/// keeps the account. Its Sub2API name predates CLIProxyAPI and stays, since saved layouts and
/// normalization name it.
pub(crate) const UPSTREAM_RESETS_SOURCE: &str = "sub2apiRateLimitResets";

/// A connection's metric definitions: those of [`METRIC_SUFFIXES`] that `keep` admits.
pub(crate) fn definition(
    provider_id: &str,
    display_name: &str,
    short_name: &str,
    keep: impl Fn(&str) -> bool,
) -> ProviderDefinition {
    let metric_id = |suffix: &str| format!("{provider_id}.{suffix}");
    let all = vec![
        MetricDefinition::quota(
            &metric_id("session"),
            "Session",
            "session",
            true,
            true,
            MetricSection::AlwaysVisible,
            true,
            "S",
        ),
        MetricDefinition::quota_or_value(
            &metric_id("daily"),
            "Daily",
            "daily",
            false,
            MetricSection::OnDemand,
            false,
            "D",
        ),
        MetricDefinition::quota_or_value(
            &metric_id("weekly"),
            "Weekly",
            "weekly",
            true,
            MetricSection::AlwaysVisible,
            true,
            "W",
        ),
        MetricDefinition::quota_or_value(
            &metric_id("monthly"),
            "Monthly",
            "monthly",
            false,
            MetricSection::OnDemand,
            false,
            "M",
        ),
        MetricDefinition::quota(
            &metric_id("sonnet"),
            "Sonnet",
            "sonnet",
            false,
            false,
            MetricSection::OnDemand,
            false,
            "Sn",
        ),
        MetricDefinition::quota(
            &metric_id("fable"),
            "Fable",
            "fable",
            false,
            false,
            MetricSection::OnDemand,
            false,
            "F",
        ),
        MetricDefinition::quota(
            &metric_id("claude"),
            "Claude",
            "claude",
            true,
            false,
            MetricSection::OnDemand,
            false,
            "C",
        ),
        MetricDefinition::quota(
            &metric_id("claudeWeekly"),
            "Claude Weekly",
            "claudeWeekly",
            false,
            false,
            MetricSection::OnDemand,
            false,
            "CW",
        ),
        MetricDefinition::quota_or_value(
            &metric_id("extra"),
            "Extra Usage",
            "extra",
            false,
            MetricSection::OnDemand,
            false,
            "E",
        ),
        MetricDefinition::quota(
            &metric_id("spark"),
            "Spark",
            "spark",
            false,
            true,
            MetricSection::OnDemand,
            false,
            "Sp",
        ),
        MetricDefinition::quota(
            &metric_id("sparkWeekly"),
            "Spark Weekly",
            "sparkWeekly",
            false,
            true,
            MetricSection::OnDemand,
            false,
            "SW",
        ),
        MetricDefinition::trend(&metric_id("trend")),
        MetricDefinition::value(
            &metric_id("rateLimitResets"),
            "Rate Limit Resets",
            UPSTREAM_RESETS_SOURCE,
            true,
            MetricSection::OnDemand,
            false,
            "R",
            Some("resets"),
        ),
        MetricDefinition::usage(
            &metric_id("today"),
            "Today",
            UsagePeriodSelection::Today,
            MetricSection::OnDemand,
            "T",
        ),
        MetricDefinition::usage(
            &metric_id("yesterday"),
            "Yesterday",
            UsagePeriodSelection::Yesterday,
            MetricSection::OnDemand,
            "Y",
        ),
        MetricDefinition::usage(
            &metric_id("last30"),
            "Last 30 Days",
            UsagePeriodSelection::Last30Days,
            MetricSection::OnDemand,
            "M",
        ),
    ];
    let prefix = format!("{provider_id}.");
    ProviderDefinition {
        id: provider_id.into(),
        display_name: display_name.into(),
        short_name: short_name.into(),
        fallback_enabled: false,
        local_usage_source_note: None,
        links: Vec::new(),
        metrics: all
            .into_iter()
            .filter(|metric| metric.id.strip_prefix(&prefix).is_some_and(&keep))
            .collect(),
    }
}

/// Whether an upstream account's reading reports the quota or value metric `suffix`.
pub(crate) fn upstream_reports(upstream: Upstream, suffix: &str) -> bool {
    let reported: &[&str] = match upstream {
        Upstream::Codex => &[
            "session",
            "weekly",
            "spark",
            "sparkWeekly",
            "rateLimitResets",
        ],
        Upstream::Claude => &["session", "weekly", "sonnet", "fable", "rateLimitResets"],
        Upstream::Antigravity => &["session", "weekly", "claude", "claudeWeekly"],
        Upstream::Grok => &["weekly", "monthly"],
    };
    reported.contains(&suffix)
}

/// An upstream's default layout for a metric it reports: enabled, section and Star.
pub(crate) fn upstream_layout(upstream: Upstream, suffix: &str) -> (bool, MetricSection, bool) {
    let always = MetricSection::AlwaysVisible;
    let demand = MetricSection::OnDemand;
    match upstream {
        Upstream::Claude => match suffix {
            "session" | "weekly" => (true, always, true),
            "rateLimitResets" => (true, demand, false),
            _ => (false, demand, false),
        },
        Upstream::Codex => match suffix {
            "session" | "weekly" => (true, always, true),
            "spark" | "sparkWeekly" | "rateLimitResets" => (true, demand, false),
            _ => (false, demand, false),
        },
        // Antigravity's Session and Weekly are its Gemini pool, as in the native provider.
        Upstream::Antigravity => match suffix {
            "session" | "weekly" => (true, always, true),
            "claude" | "claudeWeekly" => (true, demand, false),
            _ => (false, demand, false),
        },
        // Grok's billing period is weekly or monthly; only the reported one has data.
        Upstream::Grok => match suffix {
            "weekly" | "monthly" => (true, always, false),
            _ => (false, demand, false),
        },
    }
}

/// Orders a fresh reading's quotas as the upstream's metrics are, and clears a window whose
/// reset has already passed.
pub(crate) fn normalize_refreshed_quotas(
    upstream: Upstream,
    mut quotas: Vec<QuotaWindow>,
    now: DateTime<Utc>,
) -> Vec<QuotaWindow> {
    let expected: &[&str] = match upstream {
        Upstream::Codex => &["session", "weekly", "spark", "sparkWeekly"],
        Upstream::Claude => &["session", "weekly", "sonnet", "fable"],
        Upstream::Antigravity => &["session", "weekly", "claude", "claudeWeekly"],
        Upstream::Grok => &["weekly", "monthly"],
    };
    let mut normalized = Vec::with_capacity(quotas.len().max(expected.len()));

    for &id in expected {
        let Some(index) = quotas.iter().position(|quota| quota.id == id) else {
            continue;
        };
        let mut quota = quotas.remove(index);
        if quota
            .resets_at
            .as_ref()
            .is_some_and(|resets_at| *resets_at <= now)
        {
            quota.used_percent = 0.0;
            quota.resets_at = None;
        }
        normalized.push(quota);
    }

    normalized.extend(quotas);
    normalized
}

/// Keeps only a reading's reset credits (`source`: its official provider's metric, or one the
/// connection already read as its own), as the upstream account `account`'s: claimed for that
/// account card through the connection that keeps it, not as a local login's.
fn upstream_resets(value_metrics: &mut Vec<ValueMetric>, source: &str, account: &str) {
    value_metrics.retain_mut(|metric| {
        if metric.id != source && metric.id != UPSTREAM_RESETS_SOURCE {
            return false;
        }
        metric.id = UPSTREAM_RESETS_SOURCE.into();
        for credit in &mut metric.reset_credits {
            credit.claim_account = Some(account.to_owned());
        }
        true
    });
}

pub(crate) fn upstream_codex_resets(value_metrics: &mut Vec<ValueMetric>, account: &str) {
    upstream_resets(value_metrics, "rateLimitResets", account);
}

pub(crate) fn upstream_claude_resets(value_metrics: &mut Vec<ValueMetric>, account: &str) {
    upstream_resets(value_metrics, "claudeRateLimitResets", account);
}

/// A snapshot with no reading yet.
pub(crate) fn empty_snapshot(provider_id: &str, warnings: Vec<String>) -> ProviderSnapshot {
    ProviderSnapshot {
        upstream_provider_id: None,
        accounts: None,
        provider_id: provider_id.to_owned(),
        plan: None,
        quotas: Vec::new(),
        value_metrics: Vec::new(),
        status_metrics: Vec::new(),
        notices: Vec::new(),
        usage_histories: UsageHistories::account(UsageHistory::default()),
        warnings,
        refreshed_at: Utc::now(),
    }
}

/// The connection-level snapshot mirrors the first account and lists all of them.
pub(crate) fn connection_snapshot(
    provider_id: &str,
    accounts: Vec<AccountSnapshot>,
    total: UsageHistory,
) -> ProviderSnapshot {
    let mut snapshot = accounts
        .first()
        .map(|account| account.snapshot.clone())
        .unwrap_or_else(|| empty_snapshot(provider_id, Vec::new()));
    snapshot.usage_histories = UsageHistories::account(total);
    snapshot.accounts = Some(accounts);
    snapshot
}
