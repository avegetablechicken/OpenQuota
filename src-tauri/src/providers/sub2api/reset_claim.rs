//! Reset credits claimed through Sub2API's administrator API, which redeems them as the upstream
//! account. Sub2API picks the credit itself, so a claim first checks that the one the card offers
//! is still the one Sub2API would redeem.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde_json::Value;

use super::{
    client::{Sub2ApiClient, Sub2ApiError},
    config::StoredConfig,
    Sub2ApiMode, Sub2ApiProvider, Sub2ApiUpstream,
};
use crate::{
    models::{ResetClaimOutcome, ResetCreditKind},
    providers::{
        claude::map_sub2api_claude_reset_credits,
        codex::{client::UsageResponse, mapper::map_usage, reset_claim::outcome_from_consume},
    },
};

impl Sub2ApiProvider {
    /// Claims the reset credit expiring at `expiry` (of kind `kind`, for Claude) of the Sub2API
    /// account whose card is `account`.
    pub fn claim_reset_credit(
        &self,
        account: &str,
        expiry: Option<DateTime<Utc>>,
        kind: Option<ResetCreditKind>,
        redeem_request_id: &str,
    ) -> ResetClaimOutcome {
        let Ok(Some(config)) = self.load_config() else {
            return ResetClaimOutcome::Failed;
        };
        self.claim_reset_credit_with(&config, account, expiry, kind, redeem_request_id)
    }

    pub(super) fn claim_reset_credit_with(
        &self,
        config: &StoredConfig,
        account: &str,
        expiry: Option<DateTime<Utc>>,
        kind: Option<ResetCreditKind>,
        redeem_request_id: &str,
    ) -> ResetClaimOutcome {
        let Ok(account_id) = account.parse::<i64>() else {
            return ResetClaimOutcome::Failed;
        };
        if config.mode != Sub2ApiMode::Admin {
            return ResetClaimOutcome::Failed;
        }
        let Ok(client) = Sub2ApiClient::for_provider(&config.base_url, &self.provider_id) else {
            return ResetClaimOutcome::Failed;
        };
        let Ok(mut session) = self.session(config) else {
            return ResetClaimOutcome::Failed;
        };
        let mut request = |request: &mut dyn FnMut(&str) -> Result<Value, Sub2ApiError>| {
            self.with_session(config, &mut session, request)
        };
        match config.upstream {
            Sub2ApiUpstream::Codex => {
                let Some(expiry) = expiry else {
                    return ResetClaimOutcome::Failed;
                };
                // ChatGPT consumes the credit it picks, which Sub2API's own automatic resets
                // take to be the earliest: the card offers only that one.
                let Ok(quota) =
                    request(&mut |token| client.usage(token, account_id, Sub2ApiUpstream::Codex))
                else {
                    return ResetClaimOutcome::Failed;
                };
                if !earliest_codex_credit_expires_at(quota, expiry) {
                    return ResetClaimOutcome::NoCredit;
                }
                match request(&mut |token| client.reset_codex_quota(token, account_id)) {
                    Ok(answer) => outcome_from_consume(StatusCode::OK, &answer),
                    // Without an idempotency key, a lost answer may have consumed a credit.
                    Err(Sub2ApiError::ConnectionFailed | Sub2ApiError::InvalidResponse) => {
                        ResetClaimOutcome::Uncertain
                    }
                    Err(_) => ResetClaimOutcome::Failed,
                }
            }
            Sub2ApiUpstream::Claude => {
                let Ok(credits) =
                    request(&mut |token| client.claude_reset_credits(token, account_id))
                else {
                    return ResetClaimOutcome::Failed;
                };
                if !claude_credit_is_redeemable(&credits, expiry, kind, Utc::now()) {
                    return ResetClaimOutcome::NoCredit;
                }
                match request(&mut |token| {
                    client.redeem_claude_reset_credit(token, account_id, redeem_request_id)
                }) {
                    Ok(answer) => outcome_from_redeem(&answer),
                    // The idempotency key makes a retry replay this claim's outcome.
                    Err(_) => ResetClaimOutcome::Failed,
                }
            }
            Sub2ApiUpstream::Antigravity | Sub2ApiUpstream::Grok => ResetClaimOutcome::Failed,
        }
    }
}

/// Whether the earliest available credit of a Codex quota answer expires at `expiry`.
fn earliest_codex_credit_expires_at(quota: Value, expiry: DateTime<Utc>) -> bool {
    let response = UsageResponse {
        status: StatusCode::OK,
        headers: HashMap::new(),
        body: quota,
    };
    map_usage(&response, None, Utc::now())
        .ok()
        .and_then(|mapped| {
            mapped
                .value_metrics
                .into_iter()
                .find(|metric| metric.id == "rateLimitResets")
        })
        .and_then(|metric| metric.expiries_at.first().copied())
        .is_some_and(|earliest| same_moment(Some(earliest), Some(expiry)))
}

/// Whether Sub2API's reset credits still offer a usable credit expiring at `expiry`, of `kind`.
fn claude_credit_is_redeemable(
    credits: &Value,
    expiry: Option<DateTime<Utc>>,
    kind: Option<ResetCreditKind>,
    now: DateTime<Utc>,
) -> bool {
    map_sub2api_claude_reset_credits(credits, now).is_some_and(|metric| {
        metric.reset_credits.iter().any(|credit| {
            credit.redeemable
                && same_moment(credit.expires_at, expiry)
                && kind.is_none_or(|kind| credit.kind == kind)
        })
    })
}

fn same_moment(left: Option<DateTime<Utc>>, right: Option<DateTime<Utc>>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => {
            left.signed_duration_since(right).num_milliseconds().abs() < 1_000
        }
        (None, None) => true,
        _ => false,
    }
}

/// Maps Sub2API's redeem answer, which carries Claude's own result. Sub2API reports a redeem
/// it could not confirm as `unknown`.
fn outcome_from_redeem(answer: &Value) -> ResetClaimOutcome {
    match answer.get("outcome").and_then(Value::as_str) {
        Some("reset" | "already_used") => ResetClaimOutcome::Success,
        Some("not_limited") => ResetClaimOutcome::NothingToReset,
        Some("cooldown") => ResetClaimOutcome::Cooldown,
        Some("ineligible") => match answer.get("reason").and_then(Value::as_str) {
            Some("no_grant" | "unknown_grant" | "not_next_grant") => ResetClaimOutcome::NoCredit,
            _ => ResetClaimOutcome::Failed,
        },
        _ => ResetClaimOutcome::Uncertain,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{outcome_from_redeem, ResetClaimOutcome};

    #[test]
    fn maps_sub2api_redeem_outcomes_and_treats_unknown_ones_as_uncertain() {
        for (answer, expected) in [
            (json!({"outcome": "reset"}), ResetClaimOutcome::Success),
            (
                json!({"outcome": "already_used", "replayed": true}),
                ResetClaimOutcome::Success,
            ),
            (
                json!({"outcome": "not_limited"}),
                ResetClaimOutcome::NothingToReset,
            ),
            (json!({"outcome": "cooldown"}), ResetClaimOutcome::Cooldown),
            (
                json!({"outcome": "ineligible", "reason": "not_next_grant"}),
                ResetClaimOutcome::NoCredit,
            ),
            (
                json!({"outcome": "ineligible", "reason": "authorization_rejected"}),
                ResetClaimOutcome::Failed,
            ),
            (
                json!({"outcome": "unknown", "reason": "claim_unconfirmed"}),
                ResetClaimOutcome::Uncertain,
            ),
            (json!({}), ResetClaimOutcome::Uncertain),
        ] {
            assert_eq!(outcome_from_redeem(&answer), expected, "{answer}");
        }
    }
}
