//! A Codex account's reading from requests a relay sends as the account, read as the official
//! provider reads its own: the idle Plus window confirmed and the reset credits included. Its
//! reset credits are claimed as the official provider claims its own.

use std::{collections::HashMap, sync::Mutex};

use chrono::{DateTime, Utc};
use reqwest::StatusCode;

use super::{
    clear_idle_resets,
    client::{
        consume_reset_credit_request, read_response, reset_credits_request, usage_request,
        CONSUME_RESET_CREDIT_URL, RESET_CREDITS_URL, USAGE_URL,
    },
    confirm_idle_windows,
    mapper::map_usage,
    reset_claim::{credit_id_for_expiry, outcome_from_consume},
    CodexError,
};
use crate::{
    models::ResetClaimOutcome,
    providers::relay::{Reading, ReadingError, Send, RELAYED_TOKEN},
};

pub(crate) fn reading(
    send: Send<'_>,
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

/// Reset-credit claims sent through a relay. Each claim's credit is matched once by its expiry
/// and kept with its request id, so a retry consumes that credit or none.
#[derive(Default)]
pub(crate) struct RelayedResetClaims {
    matched: Mutex<HashMap<(String, String), String>>,
}

impl RelayedResetClaims {
    /// Claims `account`'s credit expiring at `expiry`. `account_id` is the ChatGPT account the
    /// requests name, as the reading's do.
    pub(crate) fn claim(
        &self,
        send: Send<'_>,
        account: &str,
        account_id: Option<&str>,
        expiry: DateTime<Utc>,
        redeem_request_id: &str,
    ) -> ResetClaimOutcome {
        let key = (account.to_owned(), redeem_request_id.to_owned());
        let matched = self
            .matched
            .lock()
            .ok()
            .and_then(|matched| matched.get(&key).cloned());
        let credit_id = match matched {
            Some(credit_id) => credit_id,
            None => {
                let Ok(listed) = send(&reset_credits_request(
                    RESET_CREDITS_URL,
                    RELAYED_TOKEN,
                    account_id,
                )) else {
                    return ResetClaimOutcome::Failed;
                };
                if !listed.status.is_success() {
                    return ResetClaimOutcome::Failed;
                }
                let Some(credit_id) = credit_id_for_expiry(&listed.json(), expiry) else {
                    return ResetClaimOutcome::NoCredit;
                };
                if let Ok(mut matched) = self.matched.lock() {
                    if matched.len() >= 256 {
                        matched.clear();
                    }
                    matched.insert(key, credit_id.clone());
                }
                credit_id
            }
        };
        match send(&consume_reset_credit_request(
            CONSUME_RESET_CREDIT_URL,
            RELAYED_TOKEN,
            account_id,
            &credit_id,
            redeem_request_id,
        )) {
            Ok(consumed) => outcome_from_consume(consumed.status, &consumed.json()),
            Err(_) => ResetClaimOutcome::Failed,
        }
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
