use chrono::DateTime;
use serde_json::Value;

use crate::models::{QuotaFormat, QuotaWindow};

const BUCKETS: [(&str, &str, &str, u64); 5] = [
    ("gemini-5h", "geminiPro", "Session", 5 * 60 * 60),
    ("gemini-weekly", "geminiWeekly", "Weekly", 7 * 24 * 60 * 60),
    (
        "gemini-argon-wtu-weekly",
        "argonWeekly",
        "Argon Weekly",
        7 * 24 * 60 * 60,
    ),
    ("3p-5h", "claude", "Claude", 5 * 60 * 60),
    (
        "3p-weekly",
        "claudeWeekly",
        "Claude Weekly",
        7 * 24 * 60 * 60,
    ),
];

/// How far an idle window's reset may fall short of a whole window from now: the request's
/// time and the two clocks may differ by this much.
const IDLE_MARGIN_SECONDS: i64 = 90;

/// Only an untouched five-hour session loses its rolling placeholder reset.
/// Weekly resets are retained for the shared card countdown rules.
pub(crate) fn started_reset(
    remaining: f64,
    reset: Option<chrono::DateTime<chrono::Utc>>,
    period_seconds: u64,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let idle = period_seconds == 5 * 3600
        && remaining >= 1.0
        && reset.is_some_and(|at| {
            (at - now).num_seconds() >= period_seconds as i64 - IDLE_MARGIN_SECONDS
        });
    reset.filter(|_| !idle)
}

fn used_percent_from_remaining(remaining: f64) -> f64 {
    ((1.0 - remaining.clamp(0.0, 1.0)) * 1_000_000.0).round() / 10_000.0
}

pub fn parse_quota_summary(
    value: &Value,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<Vec<QuotaWindow>> {
    let groups = value
        .pointer("/response/groups")
        .or_else(|| value.get("groups"))?
        .as_array()?;
    let mut found = std::collections::HashMap::new();
    for bucket in groups
        .iter()
        .filter_map(|group| group.get("buckets").and_then(Value::as_array))
        .flatten()
    {
        let Some(id) = bucket.get("bucketId").and_then(Value::as_str) else {
            continue;
        };
        if bucket.get("disabled").and_then(Value::as_bool) == Some(true)
            || !BUCKETS.iter().any(|spec| spec.0 == id)
            || found.contains_key(id)
        {
            continue;
        }
        let Some(fraction) = bucket.get("remainingFraction").and_then(number) else {
            continue;
        };
        let reset = bucket
            .get("resetTime")
            .and_then(Value::as_str)
            .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            .map(|date| date.to_utc());
        found.insert(id.to_owned(), (fraction, reset));
    }
    Some(
        BUCKETS
            .iter()
            .filter_map(|(bucket_id, quota_id, label, period_seconds)| {
                let (remaining, resets_at) = found.get(*bucket_id)?;
                Some(QuotaWindow {
                    clock_offset_seconds: None,
                    id: (*quota_id).into(),
                    label: (*label).into(),
                    used_percent: used_percent_from_remaining(*remaining),
                    resets_at: started_reset(*remaining, *resets_at, *period_seconds, now),
                    period_seconds: *period_seconds,
                    format: QuotaFormat::Percent,
                    used_value: None,
                    limit_value: None,
                    unit: None,
                    estimated: false,
                    source_note: None,
                })
            })
            .collect(),
    )
}

/// The windows `agy usage --json` reports. A result that is not a successful usage report, names a
/// window twice, gives a fraction outside 0..=1 or a window other than the bucket's own is rejected
/// whole, so a partial or reshaped report never replaces a reading from another source.
pub(super) fn parse_cli_usage(
    bytes: &[u8],
    now: chrono::DateTime<chrono::Utc>,
) -> Option<Vec<QuotaWindow>> {
    let result: Value = serde_json::from_slice(bytes).ok()?;
    if result["status"] != "SUCCESS" || result["command"]["name"] != "usage" {
        return None;
    }
    let groups = result.pointer("/command/data/groups")?.as_array()?;
    let mut windows: Vec<QuotaWindow> = Vec::new();
    for group in groups {
        for bucket in group.get("buckets")?.as_array()? {
            let Some((_, quota_id, label, period_seconds)) = BUCKETS
                .iter()
                .find(|spec| Some(spec.0) == bucket["id"].as_str())
            else {
                continue;
            };
            if bucket["disabled"] == true {
                continue;
            }
            let window = if *period_seconds == 5 * 60 * 60 {
                "5h"
            } else {
                "weekly"
            };
            let remaining = bucket["remaining_fraction"].as_f64()?;
            if !(0.0..=1.0).contains(&remaining)
                || bucket["window"] != window
                || windows.iter().any(|quota| quota.id == *quota_id)
            {
                return None;
            }
            // An unused window reports the epoch, or no time at all.
            let reset = match bucket["reset_time"].as_str() {
                Some(text) => Some(DateTime::parse_from_rfc3339(text).ok()?.to_utc())
                    .filter(|date| date.timestamp() > 0),
                None => None,
            };
            windows.push(QuotaWindow {
                clock_offset_seconds: None,
                id: (*quota_id).into(),
                label: (*label).into(),
                used_percent: used_percent_from_remaining(remaining),
                resets_at: started_reset(remaining, reset, *period_seconds, now),
                period_seconds: *period_seconds,
                format: QuotaFormat::Percent,
                used_value: None,
                limit_value: None,
                unit: None,
                estimated: false,
                source_note: None,
            });
        }
    }
    windows.sort_by_key(|quota| BUCKETS.iter().position(|spec| spec.1 == quota.id));
    (!windows.is_empty()).then_some(windows)
}

pub fn parse_plan(value: &Value) -> Option<String> {
    let raw = value
        .pointer("/userStatus/userTier/name")
        .or_else(|| value.pointer("/userStatus/planStatus/planInfo/planName"))
        .and_then(Value::as_str)?
        .trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(value) = raw.strip_prefix("Google AI ") {
        return Some(title_case(value));
    }
    for tier in ["Ultra", "Pro", "Free"] {
        if raw
            .to_ascii_lowercase()
            .contains(&tier.to_ascii_lowercase())
        {
            return Some(tier.into());
        }
    }
    Some(title_case(raw))
}

fn title_case(value: &str) -> String {
    value
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .filter(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use serde_json::json;

    #[test]
    fn sessions_keep_idle_semantics_but_weekly_keeps_its_reported_reset() {
        let now = DateTime::parse_from_rfc3339("2026-12-01T07:00:00Z")
            .unwrap()
            .to_utc();
        let at = |s| (now + Duration::seconds(s)).to_rfc3339();
        let q = parse_quota_summary(
            &json!({"groups": [{"buckets": [
                {"bucketId": "gemini-5h", "remainingFraction": 1, "resetTime": at(18000)},
                {"bucketId": "gemini-weekly", "remainingFraction": 1, "resetTime": at(604800)},
                {"bucketId": "3p-5h", "remainingFraction": 1, "resetTime": at(17000)},
                {"bucketId": "3p-weekly", "remainingFraction": 0.99997, "resetTime": at(604800)}
            ]}]}),
            now,
        )
        .unwrap();
        assert_eq!(q[0].resets_at, None);
        assert_eq!(q[1].resets_at, Some(now + Duration::seconds(604800)));
        assert_eq!(q[2].resets_at, Some(now + Duration::seconds(17000)));
        assert_eq!(q[3].resets_at, Some(now + Duration::seconds(604800)));
        assert_eq!(q[3].used_percent, 0.003);
    }

    #[test]
    fn summary_maps_only_explicit_enabled_percentage_windows() {
        let q = parse_quota_summary(
            &json!({"response": {"groups": [{"buckets": [
                {"bucketId": "gemini-5h", "remainingFraction": 0.745},
                {"bucketId": "gemini-weekly", "remainingFraction": "0.004"},
                {"bucketId": "3p-5h", "remainingFraction": 1, "disabled": true},
                {"bucketId": "3p-weekly", "remainingAmount": 100},
                {"bucketId": "unknown", "remainingFraction": 0.5}
            ]}]}}),
            Utc::now(),
        )
        .unwrap();
        assert_eq!(q.len(), 2);
        assert_eq!(
            (q[0].id.as_str(), q[0].used_percent, q[0].period_seconds),
            ("geminiPro", 25.5, 18000)
        );
        assert_eq!(
            (q[1].id.as_str(), q[1].used_percent, q[1].period_seconds),
            ("geminiWeekly", 99.6, 604800)
        );
        assert!(parse_quota_summary(
            &json!({"models": {"gemini": {"quotaInfo": {"remainingFraction": 0.5}}}}),
            Utc::now()
        )
        .is_none());
        assert!(parse_quota_summary(&json!({"groups": []}), Utc::now())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn plan_is_read_without_inventing_quota_from_models() {
        assert_eq!(
            parse_plan(&json!({"userStatus": {"userTier": {"name": "Google AI Pro"}}})).as_deref(),
            Some("Pro")
        );
    }

    #[test]
    fn cli_usage_maps_enabled_windows_and_rejects_invalid_reports() {
        let now = DateTime::parse_from_rfc3339("2026-12-01T07:00:00Z")
            .unwrap()
            .to_utc();
        let mut report = json!({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"buckets":[
            {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.25,"reset_time":"2027-01-01T00:00:00Z"},
            {"id":"gemini-5h","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},
            {"id":"gemini-argon-wtu-weekly","window":"weekly","remaining_fraction":0.5},
            {"id":"3p-5h","disabled":true}, {"id":"future"}
        ]}]}}});
        let read = |input: &Value| parse_cli_usage(&serde_json::to_vec(input).unwrap(), now);
        let windows = read(&report).unwrap();
        let ids: Vec<_> = windows.iter().map(|quota| quota.id.as_str()).collect();
        assert_eq!(ids, ["geminiPro", "geminiWeekly", "argonWeekly"]);
        assert!(windows[0].resets_at.is_none());
        assert_eq!(windows[1].used_percent, 75.0);
        assert!(windows[1].resets_at.is_some());
        assert_eq!(windows[2].period_seconds, 7 * 24 * 60 * 60);
        report["command"]["data"]["groups"][0]["buckets"][0]["window"] = json!("5h");
        assert!(read(&report).is_none());
        report["command"]["data"]["groups"][0]["buckets"][0]["window"] = json!("weekly");
        report["command"]["data"]["groups"][0]["buckets"][1]["remaining_fraction"] = json!(2);
        assert!(read(&report).is_none());
        report["command"]["data"]["groups"] = json!([]);
        assert!(read(&report).is_none());
        report["status"] = json!("ERROR");
        assert!(read(&report).is_none());
    }
}
