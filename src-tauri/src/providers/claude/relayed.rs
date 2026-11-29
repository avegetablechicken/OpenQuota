//! A Claude account's reading from requests a relay sends as the account, asked as Claude Code
//! asks and read as the official provider reads its own, the server clock's offset included. Its
//! banked resets are claimed as the official provider claims its own.

use chrono::{DateTime, Utc};
use reqwest::StatusCode;

use super::{
    auth::{api_base, profile_url, reset_rate_limits_url, ClaudeOAuth},
    client::{
        profile_request, read_usage, redeem_reset_credit_request, usage_request, UsageResponse,
        LEGACY_USER_AGENT, OFFICIAL_USAGE_URL, RESET_STATUS_QUERY, USAGE_QUERY, USAGE_USER_AGENT,
    },
    mapper::map_usage_at,
    reset_claim::{
        extract_organization_uuid, is_valid_request_id, outcome_from_redeem, select_grant,
        GrantSelection,
    },
    ClaudeError,
};
use crate::{
    models::{ResetClaimOutcome, ResetCreditKind},
    providers::relay::{Reading, ReadingError, Send, RELAYED_TOKEN},
};

pub(crate) fn reading(send: Send<'_>, now: DateTime<Utc>) -> Result<Reading, ReadingError> {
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

/// Claims the banked reset expiring at `expiry` of kind `kind` through a relay: the grant is
/// matched in the reset status as the official claim matches it, then redeemed once under
/// `request_id`. A redeem whose answer is lost may have been applied.
pub(crate) fn claim_reset(
    send: Send<'_>,
    expiry: Option<DateTime<Utc>>,
    kind: Option<ResetCreditKind>,
    request_id: &str,
) -> ResetClaimOutcome {
    if !is_valid_request_id(request_id) {
        return ResetClaimOutcome::Failed;
    }
    // The relay reaches Claude itself, never through a local endpoint override.
    let base = api_base(OFFICIAL_USAGE_URL);
    let Ok(profile) = send(&profile_request(&profile_url(&base), RELAYED_TOKEN)) else {
        return ResetClaimOutcome::Failed;
    };
    if !profile.status.is_success() {
        return ResetClaimOutcome::Failed;
    }
    let Some(organization_uuid) = extract_organization_uuid(&profile.json()) else {
        return ResetClaimOutcome::Failed;
    };
    let Ok(status_request) = usage_request(
        OFFICIAL_USAGE_URL,
        RELAYED_TOKEN,
        RESET_STATUS_QUERY,
        USAGE_USER_AGENT,
        true,
    ) else {
        return ResetClaimOutcome::Failed;
    };
    let Ok(status) = send(&status_request) else {
        return ResetClaimOutcome::Failed;
    };
    let body = status.json();
    if !status.status.is_success() || !body.is_object() {
        return ResetClaimOutcome::Failed;
    }
    let grant_id = match select_grant(&body, expiry, kind, Utc::now()) {
        GrantSelection::Matched(grant_id) => grant_id,
        GrantSelection::NotLimited => return ResetClaimOutcome::NothingToReset,
        GrantSelection::Cooldown => return ResetClaimOutcome::Cooldown,
        GrantSelection::NoCredit => return ResetClaimOutcome::NoCredit,
    };
    match send(&redeem_reset_credit_request(
        &reset_rate_limits_url(&base, &organization_uuid),
        RELAYED_TOKEN,
        &grant_id,
        request_id,
    )) {
        Ok(redeemed) => outcome_from_redeem(redeemed.status, &redeemed.json()).0,
        Err(_) => ResetClaimOutcome::Uncertain,
    }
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
