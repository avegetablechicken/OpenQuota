use crate::models::{MetricLayout, MetricSection, ProviderDefinition};
use crate::providers::upstream_accounts::{self, Upstream};

use super::config::{StoredConfig, Sub2ApiMode, Sub2ApiUpstream, METRIC_TEMPLATE_VERSION};

/// A connection's definition, for tests that need one without its credential store.
#[cfg(test)]
pub(crate) fn test_definition(provider_id: &str) -> ProviderDefinition {
    definition_for(provider_id, "Sub2API")
}

pub(super) fn definition_for(provider_id: &str, display_name: &str) -> ProviderDefinition {
    upstream_accounts::definition(provider_id, display_name, "S2", |_| true)
}

/// The upstream id a Sub2API track reports, as passed to [`track_shows_metric`].
pub fn track_provider_id(mode: Sub2ApiMode, upstream: Sub2ApiUpstream) -> &'static str {
    match mode {
        Sub2ApiMode::Subscription => "subscription",
        Sub2ApiMode::Admin => upstream.provider_id(),
    }
}

/// The track a [`track_provider_id`] names. Subscription templates do not depend on the upstream.
pub(super) fn track_for_id(track: &str) -> Option<(Sub2ApiMode, Sub2ApiUpstream)> {
    [
        (Sub2ApiMode::Subscription, Sub2ApiUpstream::Codex),
        (Sub2ApiMode::Admin, Sub2ApiUpstream::Codex),
        (Sub2ApiMode::Admin, Sub2ApiUpstream::Claude),
        (Sub2ApiMode::Admin, Sub2ApiUpstream::Antigravity),
        (Sub2ApiMode::Admin, Sub2ApiUpstream::Grok),
    ]
    .into_iter()
    .find(|(mode, upstream)| track_provider_id(*mode, *upstream) == track)
}

/// The default metric layout of the track a [`track_provider_id`] names.
pub fn metric_template_for_track(provider_id: &str, track: &str) -> Option<Vec<MetricLayout>> {
    track_for_id(track).map(|(mode, upstream)| metric_template(provider_id, upstream, mode))
}

/// Whether a connection's metric can report data on `track`. `None` is a Track not yet read.
///
/// Only [`crate::metric_policy`] asks this; everything else asks the policy.
pub(crate) fn track_shows_metric(
    provider_id: &str,
    metric_id: &str,
    upstream_provider_id: Option<&str>,
) -> bool {
    let Some(suffix) = metric_id
        .strip_prefix(provider_id)
        .and_then(|rest| rest.strip_prefix('.'))
    else {
        return true;
    };
    if upstream_provider_id == Some("subscription") {
        return matches!(
            suffix,
            "daily" | "weekly" | "monthly" | "today" | "yesterday" | "last30" | "trend"
        );
    }
    let Some(upstream) = upstream_provider_id.and_then(Upstream::from_provider_id) else {
        return !matches!(
            suffix,
            "daily" | "monthly" | "extra" | "claude" | "claudeWeekly"
        );
    };
    matches!(
        suffix,
        "weekly" | "trend" | "today" | "yesterday" | "last30"
    ) || upstream_accounts::upstream_reports(upstream, suffix)
}

/// Whether a subscription reports this metric as a percentage of a limit: daily, weekly, monthly.
pub(crate) fn subscription_percentage_metric(metric_id: &str) -> bool {
    matches!(
        metric_id.rsplit('.').next(),
        Some("daily" | "weekly" | "monthly")
    )
}

pub fn metric_template(
    provider_id: &str,
    upstream: Sub2ApiUpstream,
    mode: Sub2ApiMode,
) -> Vec<MetricLayout> {
    let always = MetricSection::AlwaysVisible;
    let demand = MetricSection::OnDemand;
    upstream_accounts::METRIC_SUFFIXES
        .iter()
        .map(|&suffix| {
            let (enabled, section, pinned) = match mode {
                Sub2ApiMode::Subscription => match suffix {
                    "daily" | "weekly" => (true, always, true),
                    "monthly" | "trend" => (true, always, false),
                    "today" | "yesterday" | "last30" => (true, demand, false),
                    _ => (false, demand, false),
                },
                Sub2ApiMode::Admin => match suffix {
                    "trend" => (true, always, false),
                    "today" | "yesterday" | "last30" => (true, demand, false),
                    _ => upstream_accounts::upstream_layout(upstream, suffix),
                },
            };
            MetricLayout {
                id: format!("{provider_id}.{suffix}"),
                enabled,
                section,
                pinned,
            }
        })
        .collect()
}

pub(super) fn should_apply_metric_template(
    previous: Option<&StoredConfig>,
    mode: Sub2ApiMode,
    upstream: Sub2ApiUpstream,
) -> bool {
    previous.is_none_or(|previous| {
        previous.metric_template_version < METRIC_TEMPLATE_VERSION
            || previous.mode != mode
            || (mode == Sub2ApiMode::Admin && previous.upstream != upstream)
    })
}
