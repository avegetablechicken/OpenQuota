//! The kinds of connection-configured provider. Code that serves every connection asks here,
//! and this is the one place that picks a kind's rules: a new kind adds a variant, not checks
//! scattered through the shared code.

use crate::models::MetricLayout;

use super::{cliproxyapi, sub2api};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sub2Api,
    CliProxyApi,
}

fn kind(provider_id: &str) -> Kind {
    if cliproxyapi::is_provider(provider_id) {
        Kind::CliProxyApi
    } else {
        Kind::Sub2Api
    }
}

/// Whether a connection's metric can report data on `track`. `None` is a Track not yet read.
pub(crate) fn track_shows_metric(provider_id: &str, metric_id: &str, track: Option<&str>) -> bool {
    match kind(provider_id) {
        Kind::Sub2Api => sub2api::track_shows_metric(provider_id, metric_id, track),
        // A CLIProxyAPI card defines only the metrics its upstream reports.
        Kind::CliProxyApi => true,
    }
}

/// The default metric layout a connection's Track applies, if the Track has one of its own.
pub(crate) fn metric_template_for_track(
    provider_id: &str,
    track: &str,
) -> Option<Vec<MetricLayout>> {
    match kind(provider_id) {
        Kind::Sub2Api => sub2api::metric_template_for_track(provider_id, track),
        // A card's upstream never changes, so its definition's defaults are its layout.
        Kind::CliProxyApi => None,
    }
}

/// A connection's server address cut back to its root: http(s) with a host and no credentials,
/// without query or fragment, and without the first of `suffixes` its path ends in. None when it
/// is not such an address.
pub(crate) fn server_url(value: &str, suffixes: &[&str]) -> Option<reqwest::Url> {
    let mut url = reqwest::Url::parse(value.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    let path = url.path().trim_end_matches('/');
    let path = suffixes
        .iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        .unwrap_or(path)
        .to_owned();
    url.set_path(if path.is_empty() { "/" } else { &path });
    Some(url)
}

/// Logs why a connection's request got no answer. Never the error's text, which can carry the
/// address and its credentials.
pub(crate) fn log_transport_failure(connection: &str, stage: &str, error: &reqwest::Error) {
    let reason = if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else {
        "transport"
    };
    crate::app_warn!("http", "{connection} {stage} request failed ({reason})");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub2api_connections_keep_their_track_rules() {
        assert!(!track_shows_metric(
            "sub2api@2",
            "sub2api@2.session",
            Some("subscription")
        ));
        assert!(track_shows_metric(
            "sub2api@2",
            "sub2api@2.session",
            Some("codex")
        ));
        assert!(!track_shows_metric(
            "sub2api",
            "sub2api.spark",
            Some("claude")
        ));
        assert_eq!(
            metric_template_for_track("sub2api", "codex"),
            sub2api::metric_template_for_track("sub2api", "codex")
        );
        assert!(metric_template_for_track("sub2api", "codex").is_some());
    }

    #[test]
    fn cliproxyapi_cards_show_their_definitions_without_a_track_template() {
        assert!(track_shows_metric(
            "cliproxyapi@codex",
            "cliproxyapi@codex.session",
            Some("codex")
        ));
        assert_eq!(
            metric_template_for_track("cliproxyapi@codex-2", "codex"),
            None
        );
    }
}
