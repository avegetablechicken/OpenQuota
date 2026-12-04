//! A Codex account's reading from requests a relay sends as the account, read as the official
//! provider reads its own: the idle Plus window confirmed and the reset credits included. Its
//! reset credits are claimed by the official provider's claims, with a relayed login.

use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde_json::Value;

use super::{
    clear_idle_resets,
    client::{
        consume_reset_credit_request, read_response, reset_credits_request, usage_request,
        CONSUME_RESET_CREDIT_URL, RESET_CREDITS_URL, USAGE_URL,
    },
    confirm_idle_windows,
    mapper::map_usage,
    reset_claim::{ResetClaimLogin, ResetClaims},
    CodexError,
};
use crate::{
    models::ResetClaimOutcome,
    providers::relay::{Reading, ReadingError, RelaySend, RELAYED_TOKEN},
};

pub(crate) fn reading(
    send: RelaySend<'_>,
    account_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Reading, ReadingError> {
    // The relay reaches ChatGPT itself, never through a local endpoint override.
    let fetch = |no_cache| {
        send(&usage_request(
            USAGE_URL,
            RELAYED_TOKEN,
            account_id,
            no_cache,
        ))
        .map_err(ReadingError::Failed)
        .and_then(|response| read_response(response).map_err(failed))
    };
    let mut response = fetch(false)?;
    if matches!(
        response.status,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
        return Err(ReadingError::SignInAgain);
    }
    let idle_windows = confirm_idle_windows(&mut response, || {
        fetch(true).map_err(|_| CodexError::ConnectionFailed)
    });
    let reset_credits = response
        .status
        .is_success()
        .then(|| {
            send(&reset_credits_request(
                RESET_CREDITS_URL,
                RELAYED_TOKEN,
                account_id,
            ))
            .ok()
            .and_then(|response| read_response(response).ok())
        })
        .flatten();
    let mut mapped = map_usage(&response, reset_credits.as_ref(), now).map_err(failed)?;
    clear_idle_resets(&mut mapped.quotas, &idle_windows);
    Ok(Reading {
        plan: mapped.plan,
        quotas: mapped.quotas,
        value_metrics: mapped.value_metrics,
    })
}

/// A credential a relay sends ChatGPT's reset-credit requests as, for a claim: `account` is its
/// card, and `account_id` the ChatGPT account the requests name, as the reading's do.
struct RelayedLogin<'a> {
    send: RelaySend<'a>,
    account: &'a str,
    account_id: Option<&'a str>,
}

/// Claims the reset credit of the credential whose card is `account`, with the official
/// provider's claims, sent through a relay.
pub(crate) fn claim_reset(
    claims: &ResetClaims,
    send: RelaySend<'_>,
    account: &str,
    account_id: Option<&str>,
    expiry: DateTime<Utc>,
    redeem_request_id: &str,
) -> ResetClaimOutcome {
    let login = RelayedLogin {
        send,
        account,
        account_id,
    };
    claims.claim(&[login], expiry, redeem_request_id)
}

impl ResetClaimLogin for RelayedLogin<'_> {
    fn identity(&self) -> Option<String> {
        Some(self.account.to_owned())
    }

    fn fetch_reset_credits(&self) -> Result<(StatusCode, Value), ()> {
        (self.send)(&reset_credits_request(
            RESET_CREDITS_URL,
            RELAYED_TOKEN,
            self.account_id,
        ))
        .map(|response| (response.status, response.json()))
        .map_err(|_| ())
    }

    fn consume_reset_credit(
        &self,
        credit_id: &str,
        redeem_request_id: &str,
    ) -> Result<(StatusCode, Value), ()> {
        (self.send)(&consume_reset_credit_request(
            CONSUME_RESET_CREDIT_URL,
            RELAYED_TOKEN,
            self.account_id,
            credit_id,
            redeem_request_id,
        ))
        .map(|response| (response.status, response.json()))
        .map_err(|_| ())
    }
}

fn failed(error: CodexError) -> ReadingError {
    match error {
        CodexError::TokenExpired => ReadingError::SignInAgain,
        CodexError::RequestFailed(status) => {
            ReadingError::Failed(format!("ChatGPT usage request failed (HTTP {status})."))
        }
        _ => ReadingError::Failed("ChatGPT returned an invalid usage response.".into()),
    }
}
