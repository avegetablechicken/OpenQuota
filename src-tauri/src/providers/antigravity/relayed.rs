//! An Antigravity account's reading from Cloud Code requests a relay sends as the account,
//! through the same requests and readings as the official provider: the quota summary, the
//! models, and the project and plan discovery.

use super::{
    client::{cloud_request, read_cloud, CloudOutcome, CLOUD_BASES},
    fetch_remote_with, AntigravityError,
};
use crate::providers::relay::{Reading, ReadingError, RelaySend, RELAYED_TOKEN};

pub(crate) fn reading(send: RelaySend<'_>) -> Result<Reading, ReadingError> {
    let snapshot = fetch_remote_with(|path, body, user_agent| {
        // As the official provider: each host in turn, the daily one first.
        for base in CLOUD_BASES {
            let request = cloud_request(base, path, RELAYED_TOKEN, &body, user_agent);
            if let Some(outcome) = send(&request).ok().as_ref().and_then(read_cloud) {
                return outcome;
            }
        }
        CloudOutcome::Unavailable
    })
    .map_err(|error| match error {
        AntigravityError::AuthExpired => ReadingError::SignInAgain,
        AntigravityError::Unavailable => {
            ReadingError::Failed("Cloud Code did not report this account's quota.".into())
        }
        other => ReadingError::Failed(other.to_string()),
    })?;
    // A connection names the Gemini pool's windows as its other upstreams name theirs.
    let quotas = snapshot
        .quotas
        .into_iter()
        .map(|mut quota| {
            quota.id = match quota.id.as_str() {
                "geminiPro" => "session".into(),
                "geminiWeekly" => "weekly".into(),
                _ => quota.id,
            };
            quota
        })
        .collect();
    Ok(Reading {
        plan: snapshot.plan,
        quotas,
        value_metrics: snapshot.value_metrics,
    })
}
