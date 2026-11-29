use std::{collections::HashMap, sync::Mutex};

use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde_json::Value;

use super::{auth::CodexAuthState, client::CodexClient};
use crate::models::{same_moment, ResetClaimOutcome};

/// A login a claim may consume a reset credit as: whose account it is, and ChatGPT's
/// reset-credit requests sent as it, by OpenQuota itself or by a relay. `Err` when a request
/// went unanswered.
pub(crate) trait ResetClaimLogin {
    fn identity(&self) -> Option<String>;
    fn fetch_reset_credits(&self) -> Result<(StatusCode, Value), ()>;
    fn consume_reset_credit(
        &self,
        credit_id: &str,
        redeem_request_id: &str,
    ) -> Result<(StatusCode, Value), ()>;
}

/// Codex reset-credit claims, however their requests travel. A claim's credit is matched once,
/// by its expiry, and kept with its request id and its owner, so a retry consumes that credit as
/// that account or nothing.
#[derive(Default)]
pub struct ResetClaims {
    matched_credit_ids: Mutex<HashMap<String, MatchedCredit>>,
}

/// A credit matched for a claim, with the account that owns it: only that account can
/// consume it.
#[derive(Debug, Clone)]
struct MatchedCredit {
    credit_id: String,
    owner: Option<String>,
}

impl ResetClaims {
    /// Claims the credit expiring at `expiry` with the first of `logins` that lists it.
    pub(crate) fn claim(
        &self,
        logins: &[impl ResetClaimLogin],
        expiry: DateTime<Utc>,
        redeem_request_id: &str,
    ) -> ResetClaimOutcome {
        let redeem_request_id = redeem_request_id.trim();
        if redeem_request_id.is_empty() || redeem_request_id.len() > 128 {
            return ResetClaimOutcome::Failed;
        }
        let cached_credit = self
            .matched_credit_ids
            .lock()
            .ok()
            .and_then(|cache| cache.get(redeem_request_id).cloned());
        let identities = logins
            .iter()
            .map(ResetClaimLogin::identity)
            .collect::<Vec<_>>();
        let (credit_id, indexes) = if let Some(cached) = cached_credit {
            let Some(indexes) = owner_indexes(&identities, cached.owner.as_deref(), None) else {
                crate::app_error!(
                    "provider:codex",
                    "reset claim credit owner is no longer logged in"
                );
                return ResetClaimOutcome::Failed;
            };
            (cached.credit_id, indexes)
        } else {
            let mut matched = None;
            for (index, login) in logins.iter().enumerate() {
                let Ok((status, body)) = login.fetch_reset_credits() else {
                    crate::app_error!("provider:codex", "reset claim list request failed");
                    return ResetClaimOutcome::Failed;
                };
                if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                    continue;
                }
                if !status.is_success() || !body.is_object() {
                    crate::app_error!(
                        "provider:codex",
                        "reset claim list request returned HTTP {}",
                        status.as_u16()
                    );
                    return ResetClaimOutcome::Failed;
                }
                let Some(credit_id) = credit_id_for_expiry(&body, expiry) else {
                    return ResetClaimOutcome::NoCredit;
                };
                matched = Some((credit_id, index));
                break;
            }
            let Some((credit_id, index)) = matched else {
                return ResetClaimOutcome::Failed;
            };
            if let Ok(mut cache) = self.matched_credit_ids.lock() {
                if cache.len() >= 256 {
                    cache.clear();
                }
                cache.insert(
                    redeem_request_id.to_owned(),
                    MatchedCredit {
                        credit_id: credit_id.clone(),
                        owner: identities[index].clone(),
                    },
                );
            }
            let owner = identities[index].as_deref();
            let indexes =
                owner_indexes(&identities, owner, Some(index)).unwrap_or_else(|| vec![index]);
            (credit_id, indexes)
        };

        for index in indexes {
            let Ok((status, body)) =
                logins[index].consume_reset_credit(&credit_id, redeem_request_id)
            else {
                crate::app_error!("provider:codex", "reset claim consume request failed");
                return ResetClaimOutcome::Failed;
            };
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                continue;
            }
            let outcome = outcome_from_consume(status, &body);
            if outcome == ResetClaimOutcome::Failed {
                crate::app_error!(
                    "provider:codex",
                    "reset claim consume returned an unsupported response (HTTP {})",
                    status.as_u16()
                );
            }
            return outcome;
        }
        ResetClaimOutcome::Failed
    }
}

/// The official provider's claims: as each local Codex login, sent by OpenQuota.
pub struct CodexResetClaimService {
    client: CodexClient,
    claims: ResetClaims,
}

/// A local Codex login, whose requests OpenQuota sends with its own token.
struct LocalLogin<'a> {
    client: &'a CodexClient,
    auth: CodexAuthState,
}

impl ResetClaimLogin for LocalLogin<'_> {
    fn identity(&self) -> Option<String> {
        self.auth.account_identity()
    }

    fn fetch_reset_credits(&self) -> Result<(StatusCode, Value), ()> {
        self.client
            .fetch_reset_credits(&self.auth.access_token, self.auth.account_id.as_deref())
            .map(|response| (response.status, response.body))
            .map_err(|_| ())
    }

    fn consume_reset_credit(
        &self,
        credit_id: &str,
        redeem_request_id: &str,
    ) -> Result<(StatusCode, Value), ()> {
        self.client
            .consume_reset_credit(
                &self.auth.access_token,
                self.auth.account_id.as_deref(),
                credit_id,
                redeem_request_id,
            )
            .map(|response| (response.status, response.body))
            .map_err(|_| ())
    }
}

impl CodexResetClaimService {
    pub fn new() -> Result<Self, super::CodexError> {
        Ok(Self {
            client: CodexClient::new()?,
            claims: ResetClaims::default(),
        })
    }

    pub fn claim(&self, expiry: DateTime<Utc>, redeem_request_id: &str) -> ResetClaimOutcome {
        let candidates = match CodexAuthState::load_candidates() {
            Ok(candidates) => candidates,
            Err(_) => {
                crate::app_error!("provider:codex", "reset claim has no usable credentials");
                return ResetClaimOutcome::Failed;
            }
        };
        let logins = candidates
            .into_iter()
            .map(|auth| LocalLogin {
                client: &self.client,
                auth,
            })
            .collect::<Vec<_>>();
        self.claims.claim(&logins, expiry, redeem_request_id)
    }
}

/// The candidates that may consume a credit owned by `owner`, in order with `first` (the
/// candidate that matched the credit) leading: every stored login of that account, since one copy
/// may hold a stale token while another is valid. Every candidate when the owner could not be
/// identified. `None` when the owner is no longer among the candidates.
fn owner_indexes(
    identities: &[Option<String>],
    owner: Option<&str>,
    first: Option<usize>,
) -> Option<Vec<usize>> {
    let mut indexes: Vec<usize> = match owner {
        Some(owner) => identities
            .iter()
            .enumerate()
            .filter(|(_, identity)| identity.as_deref() == Some(owner))
            .map(|(index, _)| index)
            .collect(),
        None => (0..identities.len()).collect(),
    };
    if indexes.is_empty() {
        return None;
    }
    if let Some(position) = first.and_then(|first| indexes.iter().position(|&i| i == first)) {
        let first = indexes.remove(position);
        indexes.insert(0, first);
    }
    Some(indexes)
}

fn credit_id_for_expiry(body: &Value, expiry: DateTime<Utc>) -> Option<String> {
    body.get("credits")?.as_array()?.iter().find_map(|credit| {
        if credit
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|status| status != "available")
        {
            return None;
        }
        let candidate = parse_expiry(credit.get("expires_at")?)?;
        same_moment(Some(candidate), Some(expiry))
            .then(|| credit.get("id")?.as_str().map(str::to_owned))?
    })
}

fn parse_expiry(value: &Value) -> Option<DateTime<Utc>> {
    if let Some(text) = value.as_str() {
        return DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|date| date.to_utc());
    }
    let seconds = value.as_f64().filter(|value| value.is_finite())?;
    DateTime::from_timestamp_millis((seconds * 1_000.0).round() as i64)
}

pub(crate) fn outcome_from_consume(status: StatusCode, body: &Value) -> ResetClaimOutcome {
    if !status.is_success() {
        return ResetClaimOutcome::Failed;
    }
    match body.get("code").and_then(Value::as_str) {
        Some("reset" | "already_redeemed") => ResetClaimOutcome::Success,
        Some("nothing_to_reset") => ResetClaimOutcome::NothingToReset,
        Some("no_credit") => ResetClaimOutcome::NoCredit,
        _ => ResetClaimOutcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use reqwest::StatusCode;
    use serde_json::json;

    use super::{credit_id_for_expiry, outcome_from_consume, owner_indexes};
    use crate::models::ResetClaimOutcome;

    #[test]
    fn a_matched_credit_is_consumed_only_by_the_account_that_owns_it() {
        let identities = [Some("account-a".to_owned()), Some("account-b".to_owned())];
        assert_eq!(
            owner_indexes(&identities, Some("account-b"), None),
            Some(vec![1])
        );
        assert_eq!(owner_indexes(&identities, Some("account-c"), None), None);
        assert_eq!(owner_indexes(&identities, None, None), Some(vec![0, 1]));
    }

    #[test]
    fn every_stored_login_of_the_owner_may_consume_with_the_matching_one_first() {
        // The same account stored twice (e.g. CODEX_HOME and the keychain): a stale first copy
        // must not hide a valid second one.
        let identities = [
            Some("account-a".to_owned()),
            Some("account-b".to_owned()),
            Some("account-a".to_owned()),
        ];
        assert_eq!(
            owner_indexes(&identities, Some("account-a"), None),
            Some(vec![0, 2])
        );
        assert_eq!(
            owner_indexes(&identities, Some("account-a"), Some(2)),
            Some(vec![2, 0])
        );
        assert_eq!(
            owner_indexes(&identities, None, Some(1)),
            Some(vec![1, 0, 2])
        );
    }

    #[test]
    fn matches_only_an_available_credit_at_the_selected_expiry() {
        let expiry = Utc.with_ymd_and_hms(2026, 7, 20, 12, 0, 0).unwrap();
        let body = json!({"credits": [
            {"id": "consumed", "status": "consumed", "expires_at": expiry.timestamp()},
            {"id": "chosen", "expires_at": "2026-07-20T12:00:00.500Z"},
            {"id": "later", "status": "available", "expires_at": expiry.timestamp() + 60}
        ]});

        assert_eq!(
            credit_id_for_expiry(&body, expiry).as_deref(),
            Some("chosen")
        );
    }

    #[test]
    fn maps_idempotent_consume_codes_and_rejects_unknown_responses() {
        for code in ["reset", "already_redeemed"] {
            assert_eq!(
                outcome_from_consume(StatusCode::OK, &json!({"code": code})),
                ResetClaimOutcome::Success
            );
        }
        assert_eq!(
            outcome_from_consume(StatusCode::OK, &json!({"code": "nothing_to_reset"})),
            ResetClaimOutcome::NothingToReset
        );
        assert_eq!(
            outcome_from_consume(StatusCode::OK, &json!({"code": "no_credit"})),
            ResetClaimOutcome::NoCredit
        );
        assert_eq!(
            outcome_from_consume(StatusCode::BAD_GATEWAY, &json!({"code": "reset"})),
            ResetClaimOutcome::Failed
        );
    }
}
