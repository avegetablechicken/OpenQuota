//! Account usage history from the OpenCode Console usage export.
//!
//! `GET /console/api/v2/usage/export` returns the workspace's usage as CSV, one row per UTC day,
//! member, provider and model, with OpenCode's own cost. It covers every device and client that
//! uses the workspace, unlike the local OpenCode database.

use chrono::{DateTime, NaiveDate, Utc};

use crate::{
    models::UsageHistory,
    pricing::{ModelPricing, TokenBreakdown},
    providers::local_usage::card_usage::DailyUsageAccumulator,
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
    let mut accumulator = DailyUsageAccumulator::default();
    for row in export_rows(csv)? {
        let tokens = row.tokens.total_tokens();
        let family = pricing.display_family(&row.model);
        if let Some(cost) = row.cost_usd {
            accumulator.add_exact_variant(row.day, tokens, cost, &family, &row.model);
        } else if tokens > 0 {
            accumulator.add_unpriced(row.day, tokens, &family, &row.model);
        }
    }
    Some(accumulator.build_for_date(now.date_naive(), ACCOUNT_SOURCE_NOTE))
}

fn export_rows(csv: &str) -> Option<Vec<ExportRow>> {
    let mut rows =
        crate::providers::cursor::csv::parse_rows(csv.trim_start_matches('\u{feff}')).into_iter();
    let headers = rows.next()?;
    let column = |name: &str| headers.iter().position(|field| field.trim() == name);
    let day = column("day")?;
    let provider = column("provider")?;
    let model = column("model")?;
    let input = column("input_tokens")?;
    let output = column("output_tokens")?;
    let cache_read = column("cache_read_tokens");
    let cache_5m = column("cache_write_5m_tokens");
    let cache_1h = column("cache_write_1h_tokens");
    let cents = column("cost_micro_cents");
    let dollars = column("cost_usd");
    if cents.is_none() && dollars.is_none() {
        return None;
    }
    let mut exported = Vec::new();
    let mut saw_hosted = false;
    for row in rows {
        if row.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        // A malformed export must not replace the cached history with a false empty one.
        let name = row.get(provider)?.trim();
        if !name.starts_with("opencode") {
            continue;
        }
        saw_hosted = true;
        let Ok(date) = NaiveDate::parse_from_str(row.get(day)?.trim(), "%Y-%m-%d") else {
            continue;
        };
        let field = |index: Option<usize>| row.get(index?).map(|value| value.trim());
        let integer = |index| {
            field(index)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or_default()
        };
        let cost_usd = field(cents)
            .and_then(|v| v.parse::<i64>().ok())
            .map(|v| v as f64 / MICRO_CENTS_PER_USD)
            .or_else(|| field(dollars).and_then(|v| v.parse::<f64>().ok()))
            .filter(|usd| usd.is_finite() && *usd >= 0.0);
        exported.push(ExportRow {
            day: date,
            model: row.get(model)?.trim().to_owned(),
            tokens: TokenBreakdown {
                input: integer(Some(input)),
                output: integer(Some(output)),
                cache_read: integer(cache_read),
                cache_write_5m: integer(cache_5m),
                cache_write_1h: integer(cache_1h),
                ..TokenBreakdown::default()
            },
            cost_usd,
        });
    }
    (!saw_hosted || !exported.is_empty()).then_some(exported)
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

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
            ["2026-12-08", "2026-11-17"]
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
        assert!(account_history("day,broken\n2026-12-08,1", now(), &pricing()).is_none());
        assert!(account_history(
            &export(&["bad-day,member,id,me,opencode-go,m,1,1,1,0,0,0,0,0"]),
            now(),
            &pricing()
        )
        .is_none());
        let empty = account_history(&export(&[]), now(), &pricing()).unwrap();
        assert!(empty.daily.is_empty());
    }
}
