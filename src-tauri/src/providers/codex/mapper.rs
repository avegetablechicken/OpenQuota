use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use crate::models::{
    MetricValue, MetricValueKind, QuotaFormat, QuotaWindow, ResetCreditDetail, ValueMetric,
};

use super::{client::UsageResponse, CodexError};

const SESSION_PERIOD_SECONDS: u64 = 5 * 60 * 60;
const WEEKLY_PERIOD_SECONDS: u64 = 7 * 24 * 60 * 60;
const CREDIT_USD_RATE: f64 = 0.04;
const IDLE_SESSION_TOLERANCE_SECONDS: i64 = 60;

pub struct MappedUsage {
    pub plan: Option<String>,
    pub quotas: Vec<QuotaWindow>,
    pub value_metrics: Vec<ValueMetric>,
}

pub fn map_usage(
    response: &UsageResponse,
    reset_credits: Option<&UsageResponse>,
    now: DateTime<Utc>,
) -> Result<MappedUsage, CodexError> {
    if response.status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(CodexError::TokenExpired);
    }
    if !response.status.is_success() {
        return Err(CodexError::RequestFailed(response.status.as_u16()));
    }
    if !response.body.is_object() {
        return Err(CodexError::InvalidResponse);
    }

    let rate_limit = response.body.get("rate_limit");
    if let Some(limits) = rate_limit.filter(|value| !value.is_null()) {
        if !limits.is_object() {
            return Err(CodexError::InvalidResponse);
        }
        for (key, header) in [
            ("primary_window", "x-codex-primary-used-percent"),
            ("secondary_window", "x-codex-secondary-used-percent"),
        ] {
            if let Some(window) = limits.get(key).filter(|value| !value.is_null()) {
                if !window.is_object()
                    || (number(window.get("used_percent")).is_none()
                        && header_number(response, header).is_none())
                {
                    return Err(CodexError::InvalidResponse);
                }
            }
        }
    }
    let mut quotas = map_classified_windows(
        rate_limit,
        WindowMetricLabels {
            session_id: "session",
            session_label: "Session",
            weekly_id: "weekly",
            weekly_label: "Weekly",
        },
        header_number(response, "x-codex-primary-used-percent"),
        header_number(response, "x-codex-secondary-used-percent"),
        now,
    );
    quotas.extend(map_spark_windows(&response.body, now));
    quotas.extend(workspace_credit_limit(&response.body));

    let mut value_metrics = Vec::new();
    if let Some(metric) = map_reset_credits(&response.body, reset_credits) {
        value_metrics.push(metric);
    }
    if let Some(balance) = read_credits_remaining(response) {
        value_metrics.push(credits_metric(balance));
    }

    if quotas.is_empty() && value_metrics.is_empty() {
        return Err(CodexError::InvalidResponse);
    }
    Ok(MappedUsage {
        plan: format_plan(response.body.get("plan_type")),
        quotas,
        value_metrics,
    })
}

fn workspace_credit_limit(body: &Value) -> Option<QuotaWindow> {
    let limit = body.pointer("/spend_control/individual_limit")?;
    let used = number(limit.get("used")).filter(|used| *used >= 0.0)?;
    let cap = number(limit.get("limit")).filter(|cap| *cap > 0.0)?;
    Some(QuotaWindow {
        clock_offset_seconds: None,
        id: "creditLimit".into(),
        label: "Credit Limit".into(),
        used_percent: (used / cap * 100.0).clamp(0.0, 100.0),
        resets_at: number(limit.get("reset_at")).and_then(timestamp),
        period_seconds: 0,
        format: QuotaFormat::Percent,
        used_value: Some(used),
        limit_value: Some(cap),
        unit: Some("credits".into()),
        estimated: false,
        source_note: None,
    })
}

fn map_spark_windows(body: &Value, now: DateTime<Utc>) -> Vec<QuotaWindow> {
    let Some(entry) = body
        .get("additional_rate_limits")
        .and_then(Value::as_array)
        .and_then(|entries| entries.iter().find(|entry| is_spark_entry(entry)))
    else {
        return Vec::new();
    };
    let rate_limit = entry.get("rate_limit");
    map_classified_windows(
        rate_limit,
        WindowMetricLabels {
            session_id: "spark",
            session_label: "Spark",
            weekly_id: "sparkWeekly",
            weekly_label: "Spark Weekly",
        },
        None,
        None,
        now,
    )
}

fn is_spark_entry(entry: &Value) -> bool {
    ["limit_name", "metered_feature"].into_iter().any(|key| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|value| value.to_ascii_lowercase().contains("spark"))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowKind {
    Session,
    Weekly,
}

struct WindowMetricLabels<'a> {
    session_id: &'a str,
    session_label: &'a str,
    weekly_id: &'a str,
    weekly_label: &'a str,
}

#[derive(Clone, Copy)]
struct WindowCandidate<'a> {
    window: Option<&'a Value>,
    used_percent: Option<f64>,
    fallback_kind: WindowKind,
}

fn map_classified_windows(
    rate_limit: Option<&Value>,
    labels: WindowMetricLabels<'_>,
    primary_header: Option<f64>,
    secondary_header: Option<f64>,
    now: DateTime<Utc>,
) -> Vec<QuotaWindow> {
    let candidates = [
        window_candidate(
            rate_limit.and_then(|value| value.get("primary_window")),
            primary_header,
            WindowKind::Session,
        ),
        window_candidate(
            rate_limit.and_then(|value| value.get("secondary_window")),
            secondary_header,
            WindowKind::Weekly,
        ),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();

    [
        map_classified_window(
            WindowKind::Session,
            labels.session_id,
            labels.session_label,
            &candidates,
            now,
        ),
        map_classified_window(
            WindowKind::Weekly,
            labels.weekly_id,
            labels.weekly_label,
            &candidates,
            now,
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn window_candidate<'a>(
    value: Option<&'a Value>,
    header_fallback: Option<f64>,
    fallback_kind: WindowKind,
) -> Option<WindowCandidate<'a>> {
    let window = value.filter(|value| value.is_object());
    if window.is_none() && header_fallback.is_none() {
        return None;
    }
    Some(WindowCandidate {
        window,
        used_percent: window
            .and_then(|window| number(window.get("used_percent")))
            .or(header_fallback),
        fallback_kind,
    })
}

fn map_classified_window(
    kind: WindowKind,
    id: &str,
    label: &str,
    candidates: &[WindowCandidate<'_>],
    now: DateTime<Utc>,
) -> Option<QuotaWindow> {
    // The service normally uses primary for five-hour limits and secondary for weekly
    // limits, but a temporarily sole weekly limit can appear in the primary slot.
    let candidate = candidates
        .iter()
        .find(|candidate| exact_kind(candidate.window) == Some(kind))
        .or_else(|| {
            candidates.iter().find(|candidate| {
                exact_kind(candidate.window).is_none() && candidate.fallback_kind == kind
            })
        })?;
    let default_period = match kind {
        WindowKind::Session => SESSION_PERIOD_SECONDS,
        WindowKind::Weekly => WEEKLY_PERIOD_SECONDS,
    };
    map_window(id, label, *candidate, default_period, now)
}

fn exact_kind(window: Option<&Value>) -> Option<WindowKind> {
    match window.and_then(|window| number(window.get("limit_window_seconds"))) {
        Some(seconds) if seconds == SESSION_PERIOD_SECONDS as f64 => Some(WindowKind::Session),
        Some(seconds) if seconds == WEEKLY_PERIOD_SECONDS as f64 => Some(WindowKind::Weekly),
        _ => None,
    }
}

fn map_window(
    id: &str,
    label: &str,
    candidate: WindowCandidate<'_>,
    default_period: u64,
    now: DateTime<Utc>,
) -> Option<QuotaWindow> {
    let used_percent = candidate.used_percent?;
    let resets_at = candidate.window.and_then(|window| {
        number(window.get("reset_at"))
            .and_then(timestamp)
            .or_else(|| {
                number(window.get("reset_after_seconds")).and_then(|seconds| {
                    // Out-of-range server values must not panic chrono arithmetic.
                    Duration::try_milliseconds((seconds * 1000.0) as i64)
                        .and_then(|offset| now.checked_add_signed(offset))
                })
            })
    });
    let period_seconds = candidate
        .window
        .and_then(|window| number(window.get("limit_window_seconds")))
        .map(|value| value.max(0.0) as u64)
        .unwrap_or(default_period);
    Some(QuotaWindow {
        clock_offset_seconds: None,
        id: id.to_owned(),
        label: label.to_owned(),
        used_percent,
        resets_at,
        period_seconds,
        format: QuotaFormat::Percent,
        used_value: None,
        limit_value: None,
        unit: None,
        estimated: false,
        source_note: None,
    })
}

/// A five-hour window that starts on first use: the account's session, or Spark's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartOnUseWindow {
    Session,
    Spark,
}

impl StartOnUseWindow {
    pub fn quota_id(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Spark => "spark",
        }
    }

    fn rate_limit(self, body: &Value) -> Option<&Value> {
        match self {
            Self::Session => body.get("rate_limit"),
            Self::Spark => body
                .get("additional_rate_limits")
                .and_then(Value::as_array)
                .and_then(|entries| entries.iter().find(|entry| is_spark_entry(entry)))
                .and_then(|entry| entry.get("rate_limit")),
        }
    }
}

/// An unused five-hour window can be reported as a placeholder whose reset stays
/// five hours away. A real window that just started looks the same in a single
/// reading, so this only identifies the windows of a reading that need confirmation.
/// As in Copool, the account session is checked on Plus plans only.
pub fn idle_session_candidates(
    response: &UsageResponse,
    received_at: DateTime<Utc>,
) -> Vec<StartOnUseWindow> {
    if !response.status.is_success() {
        return Vec::new();
    }
    [StartOnUseWindow::Session, StartOnUseWindow::Spark]
        .into_iter()
        .filter(|kind| *kind != StartOnUseWindow::Session || is_plus_plan(&response.body))
        .filter(|kind| idle_window_candidate(&response.body, *kind, received_at))
        .collect()
}

fn idle_window_candidate(body: &Value, kind: StartOnUseWindow, received_at: DateTime<Utc>) -> bool {
    let Some(window) = session_window(kind.rate_limit(body)) else {
        return false;
    };
    number(window.get("used_percent")) == Some(0.0)
        && number(window.get("limit_window_seconds"))
            .is_none_or(|seconds| seconds == 0.0 || seconds == SESSION_PERIOD_SECONDS as f64)
        && session_reset_at(body, kind).is_some_and(|reset| {
            (reset - received_at.timestamp() - SESSION_PERIOD_SECONDS as i64).abs()
                <= IDLE_SESSION_TOLERANCE_SECONDS
        })
}

/// A placeholder's reset moves forward with the clock between two readings,
/// while a started window keeps a fixed deadline.
pub fn moving_idle_session(
    kind: StartOnUseWindow,
    first: &UsageResponse,
    first_received_at: DateTime<Utc>,
    latest: &UsageResponse,
    latest_received_at: DateTime<Utc>,
) -> bool {
    if !idle_session_candidates(first, first_received_at).contains(&kind)
        || !idle_session_candidates(latest, latest_received_at).contains(&kind)
    {
        return false;
    }
    let elapsed = latest_received_at.timestamp() - first_received_at.timestamp();
    match (
        session_reset_at(&first.body, kind),
        session_reset_at(&latest.body, kind),
    ) {
        // Allow a second of rounding or network jitter, never a fixed reset.
        (Some(before), Some(after)) => {
            elapsed > 0 && after > before && (after - before - elapsed).abs() <= 1
        }
        _ => false,
    }
}

fn is_plus_plan(body: &Value) -> bool {
    body.get("plan_type")
        .and_then(Value::as_str)
        .is_some_and(|plan| plan.trim().eq_ignore_ascii_case("plus"))
}

/// The window `map_classified_window` would present as the five-hour window.
fn session_window(rate_limit: Option<&Value>) -> Option<&Value> {
    let rate_limit = rate_limit?;
    let primary = rate_limit
        .get("primary_window")
        .filter(|value| value.is_object());
    let secondary = rate_limit
        .get("secondary_window")
        .filter(|value| value.is_object());
    [primary, secondary]
        .into_iter()
        .flatten()
        .find(|window| exact_kind(Some(window)) == Some(WindowKind::Session))
        .or_else(|| primary.filter(|window| exact_kind(Some(window)).is_none()))
}

fn session_reset_at(body: &Value, kind: StartOnUseWindow) -> Option<i64> {
    session_window(kind.rate_limit(body))
        .and_then(|window| number(window.get("reset_at")))
        .filter(|reset| *reset > 0.0)
        .map(|reset| reset.floor() as i64)
}

fn map_reset_credits(body: &Value, dedicated: Option<&UsageResponse>) -> Option<ValueMetric> {
    let source = reset_credits_source(body, dedicated)?;
    let count = number(source.get("available_count"))?;
    if count < 0.0 {
        return None;
    }
    let mut expiries_at = source
        .get("credits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|credit| {
            credit
                .get("status")
                .and_then(Value::as_str)
                .is_none_or(|status| status == "available")
        })
        .filter_map(|credit| parse_expiry(credit.get("expires_at")))
        .collect::<Vec<_>>();
    expiries_at.sort();
    // Each listed credit can be consumed; the claim finds its owner among the logins.
    let reset_credits = expiries_at
        .iter()
        .map(|expiry| ResetCreditDetail {
            claim_account: None,
            expires_at: Some(*expiry),
            kind: None,
            redeemable: true,
        })
        .collect();
    Some(ValueMetric {
        id: "rateLimitResets".into(),
        label: "Rate Limit Resets".into(),
        values: vec![MetricValue {
            number: count.floor(),
            kind: MetricValueKind::Count,
            label: Some("available".into()),
            estimated: false,
        }],
        expiries_at,
        reset_credits,
    })
}

fn reset_credits_source<'a>(
    body: &'a Value,
    dedicated: Option<&'a UsageResponse>,
) -> Option<&'a Value> {
    if let Some(response) = dedicated.filter(|response| response.status.is_success()) {
        if response.body.is_object() && number(response.body.get("available_count")).is_some() {
            return Some(&response.body);
        }
    }
    body.get("rate_limit_reset_credits")
        .filter(|value| value.is_object())
}

fn credits_metric(remaining: f64) -> ValueMetric {
    let credits = remaining.max(0.0).floor();
    ValueMetric {
        id: "credits".into(),
        label: "Extra Usage".into(),
        values: vec![
            MetricValue {
                number: credits * CREDIT_USD_RATE,
                kind: MetricValueKind::Dollars,
                label: None,
                estimated: true,
            },
            MetricValue {
                number: credits,
                kind: MetricValueKind::Count,
                label: Some("credits".into()),
                estimated: false,
            },
        ],
        expiries_at: Vec::new(),
        reset_credits: Vec::new(),
    }
}

fn read_credits_remaining(response: &UsageResponse) -> Option<f64> {
    if let Some(credits) = response.body.get("credits") {
        if let Some(balance) = number(credits.get("balance")) {
            return Some(balance);
        }
        if credits.get("has_credits").and_then(Value::as_bool) == Some(false) {
            return Some(0.0);
        }
    }
    header_number(response, "x-codex-credits-balance")
}

fn parse_expiry(value: Option<&Value>) -> Option<DateTime<Utc>> {
    if let Some(value) = value.and_then(Value::as_str) {
        return DateTime::parse_from_rfc3339(value)
            .ok()
            .map(|date| date.to_utc());
    }
    number(value).and_then(timestamp)
}

fn timestamp(seconds: f64) -> Option<DateTime<Utc>> {
    if !seconds.is_finite() {
        return None;
    }
    let whole = seconds.floor() as i64;
    let nanos = ((seconds - seconds.floor()) * 1_000_000_000.0) as u32;
    DateTime::from_timestamp(whole, nanos)
}

fn header_number(response: &UsageResponse, name: &str) -> Option<f64> {
    response
        .headers
        .get(name)
        .and_then(|value| value.parse().ok())
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(|value| {
        value
            .as_f64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            .filter(|number| number.is_finite())
    })
}

fn format_plan(value: Option<&Value>) -> Option<String> {
    let raw = value?.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(match raw.to_ascii_lowercase().as_str() {
        "prolite" => "Pro 5x".to_owned(),
        "pro" => "Pro 20x".to_owned(),
        _ => raw
            .split('_')
            .map(|part| {
                let mut characters = part.chars();
                characters
                    .next()
                    .map(|first| first.to_uppercase().collect::<String>() + characters.as_str())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use chrono::{DateTime, TimeZone, Utc};
    use reqwest::StatusCode;
    use serde_json::{json, Value};

    use super::{
        idle_session_candidates, map_usage, StartOnUseWindow, SESSION_PERIOD_SECONDS,
        WEEKLY_PERIOD_SECONDS,
    };

    fn idle_session_candidate(response: &UsageResponse, received_at: DateTime<Utc>) -> bool {
        idle_session_candidates(response, received_at).contains(&StartOnUseWindow::Session)
    }

    fn moving_idle_session(
        first: &UsageResponse,
        first_received_at: DateTime<Utc>,
        latest: &UsageResponse,
        latest_received_at: DateTime<Utc>,
    ) -> bool {
        super::moving_idle_session(
            StartOnUseWindow::Session,
            first,
            first_received_at,
            latest,
            latest_received_at,
        )
    }
    use crate::{
        models::{
            AppSettings, MetricLayout, MetricSection, MetricValueKind, NotificationPreferences,
            ProviderLayout, ProviderSnapshot, ValueMetric,
        },
        pacing::{Milestone, NotificationEvaluator},
        providers::{codex::client::UsageResponse, ProviderRegistry},
    };

    fn response(body: Value) -> UsageResponse {
        UsageResponse {
            status: StatusCode::OK,
            headers: HashMap::new(),
            body,
        }
    }

    #[test]
    fn forbidden_usage_is_not_misclassified_as_an_expired_token() {
        let response = UsageResponse {
            status: StatusCode::FORBIDDEN,
            headers: HashMap::new(),
            body: Value::Null,
        };

        assert!(matches!(
            map_usage(&response, None, Utc::now()),
            Err(crate::providers::codex::CodexError::RequestFailed(403))
        ));
    }

    #[test]
    fn workspace_allocation_uses_reported_credits_and_reset() {
        let now = Utc::now();
        let body = json!({"spend_control":{"individual_limit":{"used":"25.5","limit":"100","reset_at":1800000000}}});
        let mapped = map_usage(&response(body), None, now).unwrap();
        let quota = mapped
            .quotas
            .iter()
            .find(|quota| quota.id == "creditLimit")
            .unwrap();
        assert_eq!(quota.used_percent, 25.5);
        assert_eq!(quota.resets_at.unwrap().timestamp(), 1800000000);
        assert!(super::workspace_credit_limit(
            &json!({"spend_control":{"individual_limit":{"used":"0","limit":"0"}}})
        )
        .is_none());
    }

    fn value_metric<'a>(mapped: &'a super::MappedUsage, id: &str) -> &'a ValueMetric {
        mapped
            .value_metrics
            .iter()
            .find(|metric| metric.id == id)
            .unwrap()
    }

    #[test]
    fn maps_body_windows_before_header_fallbacks() {
        let response = UsageResponse {
            status: StatusCode::OK,
            headers: HashMap::from([
                ("x-codex-primary-used-percent".into(), "99".into()),
                ("x-codex-secondary-used-percent".into(), "50".into()),
            ]),
            body: json!({
                "plan_type": "prolite",
                "rate_limit": {
                    "primary_window": {"used_percent": 10, "reset_after_seconds": 60},
                    "secondary_window": {"used_percent": 20, "reset_after_seconds": 120}
                }
            }),
        };
        let now = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let mapped = map_usage(&response, None, now).unwrap();
        assert_eq!(mapped.plan.as_deref(), Some("Pro 5x"));
        assert_eq!(mapped.quotas[0].used_percent, 10.0);
        assert_eq!(mapped.quotas[1].used_percent, 20.0);
        assert_eq!(mapped.quotas[0].period_seconds, SESSION_PERIOD_SECONDS);
    }

    #[test]
    fn out_of_range_reset_after_seconds_is_ignored_instead_of_panicking() {
        let now = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let mapped = map_usage(
            &response(json!({
                "rate_limit": {
                    "primary_window": {"used_percent": 10, "reset_after_seconds": 1e300}
                }
            })),
            None,
            now,
        )
        .unwrap();
        assert_eq!(mapped.quotas[0].used_percent, 10.0);
        assert_eq!(mapped.quotas[0].resets_at, None);
    }

    #[test]
    fn maps_weekly_only_primary_window_by_duration() {
        let now = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let mapped = map_usage(
            &response(json!({
                "rate_limit": {
                    "primary_window": {
                        "used_percent": 5,
                        "limit_window_seconds": 604800,
                        "reset_after_seconds": 60
                    },
                    "secondary_window": null
                }
            })),
            None,
            now,
        )
        .unwrap();

        assert_eq!(mapped.quotas.len(), 1);
        assert_eq!(mapped.quotas[0].id, "weekly");
        assert_eq!(mapped.quotas[0].used_percent, 5.0);
        assert_eq!(mapped.quotas[0].period_seconds, WEEKLY_PERIOD_SECONDS);
    }

    #[test]
    fn weekly_only_mapping_keeps_session_and_weekly_notification_baselines_separate() {
        let now = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let registry =
            ProviderRegistry::from_definitions(vec![crate::providers::codex::definition()])
                .unwrap();
        let settings = AppSettings {
            providers: vec![ProviderLayout {
                id: "codex".into(),
                enabled: true,
                detected: true,
                expanded: false,
                metrics: ["codex.session", "codex.weekly"]
                    .into_iter()
                    .map(|id| MetricLayout {
                        id: id.into(),
                        enabled: true,
                        section: MetricSection::AlwaysVisible,
                        pinned: false,
                    })
                    .collect(),
            }],
            notifications: NotificationPreferences {
                almost_out: false,
                cutting_it_close: false,
                will_run_out: true,
                ..NotificationPreferences::default()
            },
            ..AppSettings::default()
        };
        let snapshot = |duration: u64, used_percent: f64| {
            let mapped = map_usage(
                &response(json!({
                    "rate_limit": {
                        "primary_window": {
                            "used_percent": used_percent,
                            "limit_window_seconds": duration,
                            "reset_after_seconds": duration / 2
                        },
                        "secondary_window": null
                    }
                })),
                None,
                now,
            )
            .unwrap();
            ProviderSnapshot {
                upstream_provider_id: None,
                accounts: None,
                provider_id: "codex".into(),
                plan: mapped.plan,
                quotas: mapped.quotas,
                value_metrics: mapped.value_metrics,
                status_metrics: Vec::new(),
                notices: Vec::new(),
                usage_histories: Default::default(),
                warnings: Vec::new(),
                refreshed_at: now,
            }
        };
        let evaluator = NotificationEvaluator::default();

        assert!(evaluator
            .evaluate(
                &snapshot(SESSION_PERIOD_SECONDS, 10.0),
                &settings,
                &registry,
                now,
            )
            .is_empty());
        assert!(evaluator
            .evaluate(
                &snapshot(WEEKLY_PERIOD_SECONDS, 60.0),
                &settings,
                &registry,
                now,
            )
            .is_empty());
        let alerts = evaluator.evaluate(
            &snapshot(SESSION_PERIOD_SECONDS, 60.0),
            &settings,
            &registry,
            now,
        );
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].metric, "Session");
        assert_eq!(alerts[0].milestone, Milestone::WillRunOut);
    }

    fn plus_reading(reset_at: i64, used_percent: f64) -> UsageResponse {
        response(json!({
            "plan_type": "plus",
            "rate_limit": {
                "primary_window": {
                    "used_percent": used_percent,
                    "limit_window_seconds": 18000,
                    "reset_at": reset_at
                },
                "secondary_window": {
                    "used_percent": 12,
                    "limit_window_seconds": 604800,
                    "reset_at": 1_000_000
                }
            }
        }))
    }

    fn at(seconds: i64) -> chrono::DateTime<Utc> {
        Utc.timestamp_opt(seconds, 0).unwrap()
    }

    #[test]
    fn only_empty_plus_sessions_near_five_hours_need_confirmation() {
        assert!(idle_session_candidate(&plus_reading(19000, 0.0), at(1000)));
        assert!(idle_session_candidate(&plus_reading(18940, 0.0), at(1000)));
        assert!(!idle_session_candidate(&plus_reading(18939, 0.0), at(1000)));
        assert!(!idle_session_candidate(&plus_reading(19061, 0.0), at(1000)));
        assert!(!idle_session_candidate(&plus_reading(19000, 0.1), at(1000)));

        let mut pro = plus_reading(19000, 0.0);
        pro.body["plan_type"] = json!("pro");
        assert!(!idle_session_candidate(&pro, at(1000)));

        let mut failed = plus_reading(19000, 0.0);
        failed.status = StatusCode::INTERNAL_SERVER_ERROR;
        assert!(!idle_session_candidate(&failed, at(1000)));

        let relative_only = response(json!({
            "plan_type": "plus",
            "rate_limit": {"primary_window": {
                "used_percent": 0, "limit_window_seconds": 18000, "reset_after_seconds": 18000
            }}
        }));
        assert!(!idle_session_candidate(&relative_only, at(1000)));
    }

    #[test]
    fn a_sole_weekly_primary_window_is_never_an_idle_session() {
        let weekly_only = response(json!({
            "plan_type": "plus",
            "rate_limit": {"primary_window": {
                "used_percent": 0, "limit_window_seconds": 604800, "reset_at": 19000
            }}
        }));
        assert!(!idle_session_candidate(&weekly_only, at(1000)));
    }

    #[test]
    fn fixed_resets_or_new_usage_never_confirm_an_idle_session() {
        let first = plus_reading(19000, 0.0);
        assert!(moving_idle_session(
            &first,
            at(1000),
            &plus_reading(19002, 0.0),
            at(1002)
        ));
        assert!(!moving_idle_session(
            &first,
            at(1000),
            &plus_reading(19000, 0.0),
            at(1002)
        ));
        assert!(!moving_idle_session(
            &first,
            at(1000),
            &plus_reading(19002, 0.1),
            at(1002)
        ));
        assert!(!moving_idle_session(
            &first,
            at(1000),
            &plus_reading(19000, 0.0),
            at(1000)
        ));
        assert!(!moving_idle_session(
            &first,
            at(1000),
            &plus_reading(19020, 0.0),
            at(1002)
        ));
        assert!(!moving_idle_session(
            &first,
            at(1000),
            &plus_reading(19001, 0.0),
            at(999)
        ));
    }

    fn spark_reading(plan: &str, reset_at: i64, used_percent: f64) -> UsageResponse {
        response(json!({
            "plan_type": plan,
            "rate_limit": {
                "primary_window": {
                    "used_percent": 20,
                    "limit_window_seconds": 18000,
                    "reset_at": 9000
                }
            },
            "additional_rate_limits": [{
                "limit_name": "GPT-Codex-Spark",
                "rate_limit": {
                    "primary_window": {
                        "used_percent": used_percent,
                        "limit_window_seconds": 18000,
                        "reset_at": reset_at
                    },
                    "secondary_window": {
                        "used_percent": 3,
                        "limit_window_seconds": 604800,
                        "reset_at": 500000
                    }
                }
            }]
        }))
    }

    #[test]
    fn unused_spark_windows_need_confirmation_on_any_plan() {
        for plan in ["plus", "pro"] {
            assert_eq!(
                idle_session_candidates(&spark_reading(plan, 19000, 0.0), at(1000)),
                [StartOnUseWindow::Spark],
                "{plan}"
            );
        }
        assert!(idle_session_candidates(&spark_reading("pro", 19000, 0.5), at(1000)).is_empty());
        assert!(idle_session_candidates(&spark_reading("pro", 17000, 0.0), at(1000)).is_empty());
    }

    #[test]
    fn only_a_moving_spark_reset_confirms_an_idle_spark_window() {
        let first = spark_reading("pro", 19000, 0.0);
        let moving = |latest: &UsageResponse, latest_at| {
            super::moving_idle_session(StartOnUseWindow::Spark, &first, at(1000), latest, latest_at)
        };
        assert!(moving(&spark_reading("pro", 19002, 0.0), at(1002)));
        assert!(!moving(&spark_reading("pro", 19000, 0.0), at(1002)));
        assert!(!moving(&spark_reading("pro", 19002, 1.0), at(1002)));
        // The account session is not a candidate on Pro, whatever Spark does.
        assert!(!super::moving_idle_session(
            StartOnUseWindow::Session,
            &first,
            at(1000),
            &spark_reading("pro", 19002, 0.0),
            at(1002)
        ));
    }

    #[test]
    fn unfamiliar_window_durations_keep_positional_fallbacks() {
        let mapped = map_usage(
            &response(json!({
                "rate_limit": {
                    "primary_window": {
                        "used_percent": 11,
                        "limit_window_seconds": 86400
                    },
                    "secondary_window": {
                        "used_percent": 22,
                        "limit_window_seconds": 2592000
                    }
                }
            })),
            None,
            Utc::now(),
        )
        .unwrap();

        assert_eq!(mapped.quotas[0].id, "session");
        assert_eq!(mapped.quotas[0].used_percent, 11.0);
        assert_eq!(mapped.quotas[1].id, "weekly");
        assert_eq!(mapped.quotas[1].used_percent, 22.0);
    }

    #[test]
    fn maps_spark_windows_and_matches_metered_feature() {
        let now = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let mapped = map_usage(
            &response(json!({
                "additional_rate_limits": [{
                    "limit_name": "Research Preview",
                    "metered_feature": "codex_spark_preview",
                    "rate_limit": {
                        "primary_window": {"used_percent": 25, "limit_window_seconds": 18000},
                        "secondary_window": {"used_percent": 40, "limit_window_seconds": 604800}
                    }
                }]
            })),
            None,
            now,
        )
        .unwrap();
        assert_eq!(mapped.quotas[0].id, "spark");
        assert_eq!(mapped.quotas[0].used_percent, 25.0);
        assert_eq!(mapped.quotas[1].id, "sparkWeekly");
    }

    #[test]
    fn maps_weekly_only_spark_primary_window_by_duration() {
        let mapped = map_usage(
            &response(json!({
                "additional_rate_limits": [{
                    "limit_name": "GPT-Codex-Spark",
                    "rate_limit": {
                        "primary_window": {
                            "used_percent": 7,
                            "limit_window_seconds": 604800,
                            "reset_after_seconds": 60
                        },
                        "secondary_window": null
                    }
                }]
            })),
            None,
            Utc::now(),
        )
        .unwrap();

        assert_eq!(mapped.quotas.len(), 1);
        assert_eq!(mapped.quotas[0].id, "sparkWeekly");
        assert_eq!(mapped.quotas[0].used_percent, 7.0);
        assert_eq!(mapped.quotas[0].period_seconds, WEEKLY_PERIOD_SECONDS);
    }

    #[test]
    fn ignores_non_spark_and_malformed_additional_limits() {
        let mapped = map_usage(
            &response(json!({
                "additional_rate_limits": [
                    null,
                    {"limit_name": "Some Other Model", "rate_limit": {"primary_window": {"used_percent": 50}}},
                    {"limit_name": "GPT-Codex-Spark"}
                ]
            })),
            None,
            Utc::now(),
        );
        assert!(mapped.is_err());
    }

    #[test]
    fn credits_floor_before_pricing_and_body_precedes_header() {
        let mut usage = response(json!({"credits": {"balance": 821.9}}));
        usage
            .headers
            .insert("x-codex-credits-balance".into(), "999".into());
        let mapped = map_usage(&usage, None, Utc::now()).unwrap();
        let credits = value_metric(&mapped, "credits");
        assert_eq!(credits.values[0].kind, MetricValueKind::Dollars);
        assert_eq!(credits.values[0].number, 32.84);
        assert_eq!(credits.values[1].number, 821.0);
    }

    #[test]
    fn credits_use_header_fallback_and_preserve_a_measured_zero() {
        let mut header = response(json!({}));
        header
            .headers
            .insert("x-codex-credits-balance".into(), "12.9".into());
        let mapped = map_usage(&header, None, Utc::now()).unwrap();
        assert_eq!(value_metric(&mapped, "credits").values[1].number, 12.0);

        let mapped = map_usage(
            &response(json!({"credits": {"has_credits": false}})),
            None,
            Utc::now(),
        )
        .unwrap();
        assert_eq!(value_metric(&mapped, "credits").values[1].number, 0.0);
    }

    #[test]
    fn dedicated_reset_credits_precede_credits_and_sort_available_expiries() {
        let usage = response(json!({
            "rate_limit_reset_credits": {"available_count": 9},
            "credits": {"balance": 100}
        }));
        let dedicated = response(json!({
            "available_count": 2,
            "credits": [
                {"status": "available", "expires_at": "2026-02-20T19:00:00Z"},
                {"expires_at": "2026-02-20T17:30:00Z"},
                {"status": "consumed", "expires_at": "2026-02-20T16:10:00Z"}
            ]
        }));
        let mapped = map_usage(&usage, Some(&dedicated), Utc::now()).unwrap();
        assert_eq!(mapped.value_metrics[0].id, "rateLimitResets");
        assert_eq!(mapped.value_metrics[0].values[0].number, 2.0);
        assert_eq!(mapped.value_metrics[0].expiries_at.len(), 2);
        assert!(mapped.value_metrics[0].expiries_at[0] < mapped.value_metrics[0].expiries_at[1]);
        // Each available credit is offered, naming no account or kind: the claim finds them.
        let credits = &mapped.value_metrics[0].reset_credits;
        assert_eq!(
            credits
                .iter()
                .map(|credit| credit.expires_at)
                .collect::<Vec<_>>(),
            mapped.value_metrics[0]
                .expiries_at
                .iter()
                .copied()
                .map(Some)
                .collect::<Vec<_>>()
        );
        assert!(credits.iter().all(|credit| credit.redeemable
            && credit.kind.is_none()
            && credit.claim_account.is_none()));
        assert_eq!(mapped.value_metrics[1].id, "credits");
    }

    #[test]
    fn unusable_dedicated_count_falls_back_and_zero_is_preserved() {
        let usage = response(json!({"rate_limit_reset_credits": {"available_count": 0}}));
        let dedicated = response(json!({"available_count": null}));
        let mapped = map_usage(&usage, Some(&dedicated), Utc::now()).unwrap();
        assert_eq!(
            value_metric(&mapped, "rateLimitResets").values[0].number,
            0.0
        );
    }

    #[test]
    fn non_success_dedicated_response_falls_back_to_usage_count() {
        let usage = response(json!({"rate_limit_reset_credits": {"available_count": 3}}));
        let mut dedicated = response(json!({"available_count": 9}));
        dedicated.status = StatusCode::INTERNAL_SERVER_ERROR;
        let mapped = map_usage(&usage, Some(&dedicated), Utc::now()).unwrap();
        assert_eq!(
            value_metric(&mapped, "rateLimitResets").values[0].number,
            3.0
        );
    }

    #[test]
    fn malformed_or_negative_reset_counts_are_omitted() {
        for mut body in [
            json!({"rate_limit_reset_credits": {"available_count": null}}),
            json!({"rate_limit_reset_credits": {"available_count": -1}}),
        ] {
            body["rate_limit"] = json!({"primary_window":{"used_percent":10}});
            let mapped = map_usage(&response(body), None, Utc::now()).unwrap();
            assert!(mapped
                .value_metrics
                .iter()
                .all(|metric| metric.id != "rateLimitResets"));
        }
    }

    #[test]
    fn provider_fixture_maps_subscription_windows_and_resets() {
        let response = UsageResponse {
            status: StatusCode::OK,
            headers: HashMap::new(),
            body: serde_json::from_str(include_str!("../../../tests/fixtures/codex_usage.json"))
                .unwrap(),
        };
        let now = Utc.timestamp_opt(1_800_000_000, 0).unwrap();
        let mapped = map_usage(&response, None, now).unwrap();
        assert_eq!(mapped.plan.as_deref(), Some("Plus"));
        assert_eq!(mapped.quotas.len(), 2);
        assert_eq!(mapped.quotas[0].used_percent, 37.5);
        assert_eq!(mapped.quotas[1].period_seconds, 604_800);
        assert!(mapped.quotas.iter().all(|quota| quota.resets_at.is_some()));
    }

    #[test]
    fn missing_usage_is_not_a_successful_empty_snapshot() {
        for body in [
            json!({}),
            json!({"rate_limit":{"primary_window":{},"secondary_window":{"used_percent":30}}}),
        ] {
            assert!(map_usage(&response(body), None, Utc::now()).is_err());
        }
        let mapped = map_usage(
            &response(json!({"rate_limit":{"primary_window":{"used_percent":0}}})),
            None,
            Utc::now(),
        )
        .unwrap();
        assert_eq!(mapped.quotas[0].used_percent, 0.0);
    }
}
