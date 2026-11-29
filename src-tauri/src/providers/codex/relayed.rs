//! A Codex account's reading from requests a relay sends as the account, read as the official
//! provider reads its own: the idle Plus window confirmed and the reset credits included.

use chrono::{DateTime, Utc};
use reqwest::StatusCode;

use super::{
    clear_idle_resets,
    client::{read_response, reset_credits_request, usage_request, RESET_CREDITS_URL, USAGE_URL},
    confirm_idle_windows,
    mapper::map_usage,
    CodexError,
};
use crate::providers::relay::{Reading, ReadingError, Send, RELAYED_TOKEN};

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

fn failed(error: CodexError) -> ReadingError {
    match error {
        CodexError::TokenExpired => ReadingError::SignInAgain,
        CodexError::RequestFailed(status) => {
            ReadingError::Failed(format!("ChatGPT usage request failed (HTTP {status})."))
        }
        _ => ReadingError::Failed("ChatGPT returned an invalid usage response.".into()),
    }
}
