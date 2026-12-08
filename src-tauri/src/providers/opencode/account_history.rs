//! Account usage history from the OpenCode Console usage export.
//!
//! `GET /console/api/v2/usage/export` returns the workspace's usage as CSV, one row per UTC day,
//! member, provider and model, with OpenCode's own cost. It covers every device and client that
//! uses the workspace, unlike the local OpenCode database.

use chrono::{DateTime, NaiveDate, TimeZone, Utc};

use crate::{
    models::UsageHistory,
    pricing::{ModelPricing, TokenBreakdown},
    providers::local_usage::card_usage::{self, DailyUsageAccumulator, Settled, UsageObservation},
};

pub(super) const ACCOUNT_SOURCE_NOTE: &str = "From your OpenCode Console usage export";
const MICRO_CENTS_PER_USD: f64 = 100_000_000.0;

#[derive(Debug, Clone, PartialEq)]
struct ExportRow {
    day: NaiveDate,
    model: String,
    tokens: TokenBreakdown,
    cost_usd: Option<f64>,
}

/// The card's account history from an export, or `None` when the export is not the CSV it should
/// be (such as a sign-in page).
pub(super) fn account_history(
    csv: &str,
    now: DateTime<Utc>,
    pricing: &ModelPricing,
) -> Option<UsageHistory> {
    let rows = export_rows(csv)?;
    let observations = rows.iter().map(|row| {
        // Rows are whole UTC days; noon keeps each on the same calendar date in local time
        // for every offset within twelve hours of UTC.
        let timestamp = Utc.from_utc_datetime(&row.day.and_hms_opt(12, 0, 0)?);
        let observation = UsageObservation::new(timestamp, Some(&row.model), row.tokens, None);
        let settled = Settled {
            others: false,
            cost: row.cost_usd,
            estimated: false,
            priced_tokens: row.tokens.total_tokens(),
            complete: row.cost_usd.is_some(),
            unpriced_marker_only: true,
        };
        Some((observation, settled))
    });
    let mut accumulator = DailyUsageAccumulator::default();
    card_usage::record_settled(
        observations.flatten(),
        now,
        false,
        pricing,
        &mut accumulator,
    );
    Some(accumulator.build(now, ACCOUNT_SOURCE_NOTE))
}

fn export_rows(csv: &str) -> Option<Vec<ExportRow>> {
    let records = crate::providers::cursor::csv::records(csv);
    let header = csv.lines().next()?.trim_start_matches('\u{feff}');
    if !header.starts_with("day,") {
        return None;
    }
    Some(
        records
            .into_iter()
            .filter(|record| {
                // Hosted OpenCode usage (Go and Zen) belongs on this card. Requests through the
                // member's own Claude, Codex or other subscriptions belong on those cards.
                record
                    .get("provider")
                    .is_some_and(|provider| provider.trim().starts_with("opencode"))
            })
            .filter_map(|record| {
                let day = NaiveDate::parse_from_str(record.get("day")?.trim(), "%Y-%m-%d").ok()?;
                let integer = |name: &str| {
                    record
                        .get(name)
                        .and_then(|value| value.trim().parse::<u64>().ok())
                        .unwrap_or_default()
                };
                let cost_usd = record
                    .get("cost_micro_cents")
                    .and_then(|value| value.trim().parse::<i64>().ok())
                    .map(|micro_cents| micro_cents as f64 / MICRO_CENTS_PER_USD)
                    .or_else(|| {
                        record
                            .get("cost_usd")
                            .and_then(|value| value.trim().parse::<f64>().ok())
                    })
                    .filter(|usd| usd.is_finite() && *usd >= 0.0);
                Some(ExportRow {
                    day,
                    model: record.get("model")?.trim().to_owned(),
                    tokens: TokenBreakdown {
                        input: integer("input_tokens"),
                        output: integer("output_tokens"),
                        cache_read: integer("cache_read_tokens"),
                        cache_write_5m: integer("cache_write_5m_tokens"),
                        cache_write_1h: integer("cache_write_1h_tokens"),
                        ..TokenBreakdown::default()
                    },
                    cost_usd,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use chrono::{Local, TimeZone, Utc};

    use crate::pricing::{ModelPricing, PricingCatalog, PricingSupplement};

    use super::{account_history, export_rows};

    fn pricing() -> ModelPricing {
        ModelPricing::new(
            PricingSupplement::default(),
            PricingCatalog::default(),
            PricingCatalog::default(),
        )
    }

    const HEADER: &str = "day,user_type,user_id,user_name,provider,model,requests,input_tokens,output_tokens,cache_read_tokens,cache_write_5m_tokens,cache_write_1h_tokens,cost_micro_cents,cost_usd";

    fn export(rows: &[&str]) -> String {
        std::iter::once(HEADER)
            .chain(rows.iter().copied())
            .map(|line| format!("{line}\r\n"))
            .collect()
    }

    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap()
    }

    fn local_date(year: i32, month: u32, day: u32) -> String {
        Utc.with_ymd_and_hms(year, month, day, 12, 0, 0)
            .unwrap()
            .with_timezone(&Local)
            .date_naive()
            .to_string()
    }

    #[test]
    fn builds_account_history_from_hosted_rows_with_reported_cost() {
        let csv = export(&[
            "2026-12-08,member,user_1,ada@example.com,opencode-go,glm-5.3-flash,2,11901,27,0,0,0,179865,0.00179865",
            "2026-12-08,member,user_1,ada@example.com,anthropic,claude-sonnet-5-5,9,1000,10,0,0,0,0,0.00",
            "2026-11-17,member,user_1,\"Ada, Lovelace\",opencode-go,glm-5.3-flash,32,173825,22247,1846336,0,0,9258733,0.09258733",
            "2026-10-07,service_account,svcacct_1,CI,opencode,glm-5.3,114,790290,264650,4579405,10,5,346151130,3.4615113",
        ]);

        let history = account_history(&csv, now(), &pricing()).unwrap();

        let today = history.today.unwrap();
        assert_eq!(today.tokens, 11_928);
        assert!((today.estimated_cost_usd.unwrap() - 0.00179865).abs() < 1e-12);
        assert!(!today.cost_estimated);
        let last_30 = history.last_30_days.unwrap();
        assert_eq!(last_30.tokens, 11_928 + 173_825 + 22_247 + 1_846_336);
        assert!((last_30.estimated_cost_usd.unwrap() - 0.09438598).abs() < 1e-9);
        assert_eq!(
            history
                .daily
                .iter()
                .map(|day| day.date.as_str())
                .collect::<Vec<_>>(),
            [local_date(2026, 12, 8), local_date(2026, 11, 17)]
        );
        assert!(history.unknown_models.is_empty());
    }

    #[test]
    fn rows_keep_every_token_kind_and_fall_back_to_the_dollar_cost() {
        let csv = export(&[
            "2026-10-07,member,user_1,,opencode,glm-5.3,1,10,20,30,40,50,,1.25",
            "bad-day,member,user_1,,opencode,glm-5.3,1,1,1,1,1,1,1,1",
        ]);

        let rows = export_rows(&csv).unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tokens.total_tokens(), 150);
        assert_eq!(rows[0].cost_usd, Some(1.25));
    }

    #[test]
    fn non_csv_bodies_are_not_an_empty_history() {
        assert!(account_history("<html>sign in</html>", now(), &pricing()).is_none());
        assert!(account_history("", now(), &pricing()).is_none());
        let empty = account_history(&export(&[]), now(), &pricing()).unwrap();
        assert!(empty.daily.is_empty());
    }
}
