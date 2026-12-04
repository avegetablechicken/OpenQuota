//! A Grok account's reading from requests a relay sends as the account, asked as Grok Build asks
//! and read as the official provider reads its own, with the plan its settings name.

use reqwest::StatusCode;

use super::{
    client::{authenticated_request, read_response, CREDITS_URL, SETTINGS_URL},
    mapper::{map_credits, plan_name},
    GrokError,
};
use crate::providers::relay::{Reading, ReadingError, RelaySend, RELAYED_TOKEN};

pub(crate) fn reading(send: RelaySend<'_>) -> Result<Reading, ReadingError> {
    let credits =
        send(&authenticated_request(CREDITS_URL, RELAYED_TOKEN)).map_err(ReadingError::Failed)?;
    let credits = read_response(&credits);
    if matches!(
        credits.status,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
        return Err(ReadingError::SignInAgain);
    }
    let mapped = map_credits(&credits).map_err(|error| match error {
        GrokError::InvalidAuth | GrokError::Expired => ReadingError::SignInAgain,
        _ => ReadingError::Failed("Grok returned an invalid billing response.".into()),
    })?;
    let plan = send(&authenticated_request(SETTINGS_URL, RELAYED_TOKEN))
        .ok()
        .map(|response| read_response(&response))
        .as_ref()
        .and_then(plan_name);
    Ok(Reading {
        plan,
        quotas: mapped.quotas,
        value_metrics: Vec::new(),
    })
}
