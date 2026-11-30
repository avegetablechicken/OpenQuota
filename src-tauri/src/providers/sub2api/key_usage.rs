//! Optional saved-subscription usage alongside an administrator connection's total.
use crate::models::{ProviderSnapshot, UsageHistory, UsageSource};

use super::{StoredConfig, Sub2ApiClient, Sub2ApiMode, Sub2ApiProvider};

const KEY_SOURCE: &str = "This API key";

impl Sub2ApiProvider {
    pub(super) fn append_key_usage(
        &self,
        admin: &StoredConfig,
        subscription: Option<&StoredConfig>,
        snapshot: &mut ProviderSnapshot,
    ) {
        let Some(subscription) = subscription.filter(|subscription| {
            admin.mode == Sub2ApiMode::Admin && subscription.mode == Sub2ApiMode::Subscription
        }) else {
            return;
        };
        let Some(total) = &mut snapshot.usage_histories.account else {
            return;
        };
        let result = subscription.subscription_key().and_then(|key| {
            Sub2ApiClient::for_provider(&subscription.base_url, &self.provider_id)?
                .subscription_key_history(&key, snapshot.refreshed_at)
        });
        match result {
            Ok(key_history) => attach_history(total, key_history),
            Err(_) => snapshot
                .warnings
                .push("API key usage could not be refreshed.".into()),
        }
    }
}

fn attach_history(total: &mut UsageHistory, key: UsageHistory) {
    for (total, key) in [
        (&mut total.today, key.today),
        (&mut total.yesterday, key.yesterday),
        (&mut total.last_30_days, key.last_30_days),
    ] {
        if let (Some(total), Some(key)) = (total, key) {
            total.source_breakdown = vec![UsageSource {
                source: KEY_SOURCE.into(),
                tokens: key.tokens,
                estimated_cost_usd: key.estimated_cost_usd,
                cost_estimated: key.cost_estimated,
                estimate_complete: key.estimate_complete,
            }];
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Days, Local, TimeZone, Utc};
    use serde_json::json;

    use super::*;
    use crate::models::UsageHistories;
    use crate::providers::sub2api::{reported::AccountStats, tests::serve_sequence};

    fn config(base: &str, mode: &str) -> StoredConfig {
        serde_json::from_value(json!({
            "base_url":base, "mode":mode, "api_key":"test-subscription-key",
            "email":"", "password":"", "upstream":"codex"
        }))
        .unwrap()
    }

    fn snapshot(provider: &Sub2ApiProvider) -> ProviderSnapshot {
        let mut snapshot = provider.empty_snapshot(Vec::new());
        snapshot.refreshed_at = Utc.with_ymd_and_hms(2026, 11, 20, 12, 0, 0).unwrap();
        let today = snapshot.refreshed_at.with_timezone(&Local).date_naive();
        let stats: AccountStats = serde_json::from_value(json!({"history":[
            {"date":today,"tokens":2_000,"cost":20,"actual_cost":200},
            {"date":today-Days::new(1),"tokens":1_000,"cost":10,"actual_cost":100}
        ]}))
        .unwrap();
        snapshot.usage_histories =
            UsageHistories::account(stats.into_standard_history(snapshot.refreshed_at));
        snapshot
    }

    #[test]
    fn saved_key_breakdown_uses_standard_cost_and_never_changes_admin_totals() {
        let directory = tempfile::tempdir().unwrap();
        let provider = Sub2ApiProvider::new(
            "sub2api".into(),
            "Sub2API".into(),
            directory.path().join("marker"),
            false,
        );
        let mut snapshot = snapshot(&provider);
        let today = snapshot.refreshed_at.with_timezone(&Local).date_naive();
        let (base, requests, worker) = serve_sequence(vec![json!({
            "daily_usage":[{"date":today,"total_tokens":200,"cost":2,"actual_cost":30}],
            "model_stats":[{"model":"irrelevant-model-breakdown","total_tokens":200,"cost":2}]
        })
        .to_string()]);
        // Each tracking mode can use its own entry point and provider configuration.
        let mut admin = config("http://127.0.0.1:1/admin-entry", "admin");
        admin.upstream = super::super::Sub2ApiUpstream::Claude;
        let subscription = config(&format!("{base}/v1"), "subscription");
        provider.append_key_usage(&admin, Some(&subscription), &mut snapshot);
        worker.join().unwrap();
        let request = requests.recv().unwrap();
        assert!(request.starts_with("GET /v1/usage?days=30&"));
        assert!(request
            .to_ascii_lowercase()
            .contains("authorization: bearer test-subscription-key"));
        let history = snapshot.usage_histories.account.unwrap();
        for (period, total_tokens, total_cost, key_tokens, key_cost) in [
            (history.today.unwrap(), 2_000, 20.0, 200, 2.0),
            (history.yesterday.unwrap(), 1_000, 10.0, 0, 0.0),
            (history.last_30_days.unwrap(), 3_000, 30.0, 200, 2.0),
        ] {
            assert_eq!(period.tokens, total_tokens);
            assert_eq!(period.estimated_cost_usd, Some(total_cost));
            assert_eq!(period.source_breakdown.len(), 1);
            let source = &period.source_breakdown[0];
            assert_eq!(source.source, KEY_SOURCE);
            assert_eq!(source.tokens, key_tokens);
            assert_eq!(source.estimated_cost_usd, Some(key_cost));
            assert!(!source.cost_estimated);
            assert!(source.estimate_complete);
        }
        assert!(snapshot.warnings.is_empty());
    }

    #[test]
    fn missing_subscription_and_subscription_mode_do_not_fetch_key_usage() {
        let directory = tempfile::tempdir().unwrap();
        let provider = Sub2ApiProvider::new(
            "sub2api".into(),
            "Sub2API".into(),
            directory.path().join("marker"),
            false,
        );
        let admin = config("http://127.0.0.1:1", "admin");
        let subscription = config(&admin.base_url, "subscription");
        for (active, saved) in [
            (&admin, None),
            (&admin, Some(&admin)),
            (&subscription, Some(&subscription)),
        ] {
            let mut snapshot = snapshot(&provider);
            let before = snapshot.clone();
            provider.append_key_usage(active, saved, &mut snapshot);
            assert_eq!(snapshot, before);
        }
    }

    #[test]
    fn key_summary_does_not_invent_missing_costs_or_unreported_periods() {
        let now = Utc.with_ymd_and_hms(2026, 11, 20, 12, 0, 0).unwrap();
        let (base, _requests, worker) = serve_sequence(vec![json!({
            "usage":{"today":{"total_tokens":200,"actual_cost":30}}
        })
        .to_string()]);
        let history = Sub2ApiClient::for_provider(&base, "sub2api")
            .unwrap()
            .subscription_key_history("test-key", now)
            .unwrap();
        worker.join().unwrap();
        let today = history.today.unwrap();
        assert_eq!(today.tokens, 200);
        assert_eq!(today.estimated_cost_usd, None);
        assert!(!today.estimate_complete);
        assert!(history.yesterday.is_none());
        assert!(history.last_30_days.is_none());
    }

    #[test]
    fn unavailable_key_summary_keeps_the_admin_history_and_reports_the_failure() {
        let directory = tempfile::tempdir().unwrap();
        let provider = Sub2ApiProvider::new(
            "sub2api".into(),
            "Sub2API".into(),
            directory.path().join("marker"),
            false,
        );
        let (base, _requests, worker) = serve_sequence(vec!["{}".into()]);
        let admin = config(&base, "admin");
        let subscription = config(&base, "subscription");
        let mut snapshot = snapshot(&provider);
        let before = snapshot.usage_histories.clone();
        provider.append_key_usage(&admin, Some(&subscription), &mut snapshot);
        worker.join().unwrap();
        assert_eq!(snapshot.usage_histories, before);
        assert_eq!(snapshot.warnings, ["API key usage could not be refreshed."]);
    }
}
