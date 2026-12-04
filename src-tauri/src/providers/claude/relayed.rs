//! A Claude account's reading from requests a relay sends as the account, asked as Claude Code
//! asks and read as the official provider reads its own, the server clock's offset included. Its
//! banked resets are claimed by the official provider's claims, with a relayed login.

use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde_json::Value;

use super::{
    auth::{api_base, profile_url, reset_rate_limits_url, ClaudeOAuth},
    client::{
        profile_request, read_usage, redeem_reset_credit_request, usage_request, UsageResponse,
        LEGACY_USER_AGENT, OFFICIAL_USAGE_URL, RESET_STATUS_QUERY, USAGE_QUERY, USAGE_USER_AGENT,
    },
    mapper::map_usage_at,
    reset_claim::{ClaimOwner, ResetClaimLogin, ResetClaims},
    ClaudeError,
};
use crate::{
    models::{ResetClaimOutcome, ResetCreditKind},
    providers::relay::{Reading, ReadingError, RelaySend, RELAYED_TOKEN},
};

pub(crate) fn reading(send: RelaySend<'_>, now: DateTime<Utc>) -> Result<Reading, ReadingError> {
    let ask = |user_agent, cli_app| -> Result<UsageResponse, ReadingError> {
        let request = usage_request(
            OFFICIAL_USAGE_URL,
            RELAYED_TOKEN,
            USAGE_QUERY,
            user_agent,
            cli_app,
        )
        .map_err(failed)?;
        let response = send(&request).map_err(ReadingError::Failed)?;
        read_usage(&response).map_err(failed)
    };
    let mut usage = ask(USAGE_USER_AGENT, true)?;
    // As the official provider: Claude Code's older agent only when the current one is limited,
    // and only its success replaces the first answer.
    if usage.0 == StatusCode::TOO_MANY_REQUESTS {
        if let Ok(fallback) = ask(LEGACY_USER_AGENT, false) {
            if fallback.0.is_success() {
                usage = fallback;
            }
        }
    }
    let (status, body, _, clock_offset) = usage;
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(ReadingError::SignInAgain);
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Err(ReadingError::Failed(
            "Claude is rate limiting usage requests for this account. Try again later.".into(),
        ));
    }
    // The relay names no subscription tier; the reading's own plan stands.
    let mut mapped = map_usage_at(status, &body, &ClaudeOAuth::default(), now).map_err(failed)?;
    for quota in &mut mapped.quotas {
        quota.clock_offset_seconds = clock_offset;
    }
    Ok(Reading {
        plan: mapped.plan,
        quotas: mapped.quotas,
        value_metrics: mapped.value_metrics,
    })
}

/// The credential a relay sends Claude's reset requests as, for a claim. The requests go to
/// Claude itself, never through a local endpoint override.
struct RelayedLogin<'a> {
    send: RelaySend<'a>,
}

impl ResetClaimLogin for RelayedLogin<'_> {
    fn fetch_profile(&self) -> Result<(StatusCode, Value), ()> {
        let base = api_base(OFFICIAL_USAGE_URL);
        (self.send)(&profile_request(&profile_url(&base), RELAYED_TOKEN))
            .map(|response| (response.status, response.json()))
            .map_err(|_| ())
    }

    fn fetch_reset_status(&self) -> Result<(StatusCode, Value), ()> {
        let request = usage_request(
            OFFICIAL_USAGE_URL,
            RELAYED_TOKEN,
            RESET_STATUS_QUERY,
            USAGE_USER_AGENT,
            true,
        )
        .map_err(|_| ())?;
        (self.send)(&request)
            .map(|response| (response.status, response.json()))
            .map_err(|_| ())
    }

    fn redeem_reset_credit(
        &self,
        organization_uuid: &str,
        grant_id: &str,
        request_id: &str,
    ) -> Result<(StatusCode, Value), ()> {
        let base = api_base(OFFICIAL_USAGE_URL);
        (self.send)(&redeem_reset_credit_request(
            &reset_rate_limits_url(&base, organization_uuid),
            RELAYED_TOKEN,
            grant_id,
            request_id,
        ))
        .map(|response| (response.status, response.json()))
        .map_err(|_| ())
    }
}

/// Claims the banked reset of the credential whose card is `account`, with the official
/// provider's claims, sent through a relay. The relay sends as that one credential, so its
/// profile is the account's.
pub(crate) fn claim_reset(
    claims: &ResetClaims,
    send: RelaySend<'_>,
    account: &str,
    expiry: Option<DateTime<Utc>>,
    kind: Option<ResetCreditKind>,
    request_id: &str,
) -> ResetClaimOutcome {
    let owns = |_: &Value| true;
    let current = || true;
    let owner = ClaimOwner {
        account,
        owns: &owns,
        current: &current,
    };
    claims.claim([RelayedLogin { send }], &owner, expiry, kind, request_id)
}

fn failed(error: ClaudeError) -> ReadingError {
    match error {
        ClaudeError::TokenExpired => ReadingError::SignInAgain,
        ClaudeError::RequestFailed(status) => {
            ReadingError::Failed(format!("Claude usage request failed (HTTP {status})."))
        }
        _ => ReadingError::Failed("Claude returned an invalid usage response.".into()),
    }
}
