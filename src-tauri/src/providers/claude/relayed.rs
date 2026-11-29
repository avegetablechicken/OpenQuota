//! A Claude account's reading from requests a relay sends as the account, asked as Claude Code
//! asks and read as the official provider reads its own, the server clock's offset included.

use chrono::{DateTime, Utc};
use reqwest::StatusCode;

use super::{
    auth::ClaudeOAuth,
    client::{
        read_usage, usage_request, UsageResponse, LEGACY_USER_AGENT, OFFICIAL_USAGE_URL,
        USAGE_QUERY, USAGE_USER_AGENT,
    },
    mapper::map_usage_at,
    ClaudeError,
};
use crate::providers::relay::{Reading, ReadingError, Send, RELAYED_TOKEN};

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

fn failed(error: ClaudeError) -> ReadingError {
    match error {
        ClaudeError::TokenExpired => ReadingError::SignInAgain,
        ClaudeError::RequestFailed(status) => {
            ReadingError::Failed(format!("Claude usage request failed (HTTP {status})."))
        }
        _ => ReadingError::Failed("Claude returned an invalid usage response.".into()),
    }
}
