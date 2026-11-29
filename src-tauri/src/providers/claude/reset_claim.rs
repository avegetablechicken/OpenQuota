use std::{collections::HashMap, sync::Mutex};

use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde_json::Value;

use crate::models::{same_moment, ResetClaimOutcome, ResetCreditKind};

use super::{
    accounts::{identity_for_scope, profile_matches_identity},
    auth::{load_candidates, oauth_config, ClaudeCredentialScope, ClaudeOAuthConfig},
    client::ClaudeClient,
    config,
    mapper::{classify_reset_kind, is_valid_grant_id},
};

/// A login a claim may redeem a banked reset as: Claude's profile, reset status and redeem
/// requests sent as it, by OpenQuota itself or by a relay. `Err` when a request went
/// unanswered.
pub(crate) trait ResetClaimLogin {
    fn fetch_profile(&self) -> Result<(StatusCode, Value), ()>;
    fn fetch_reset_status(&self) -> Result<(StatusCode, Value), ()>;
    fn redeem_reset_credit(
        &self,
        organization_uuid: &str,
        grant_id: &str,
        request_id: &str,
    ) -> Result<(StatusCode, Value), ()>;
}

/// The account a claim is for, and how its logins are recognized as that account's.
pub(crate) struct ClaimOwner<'a> {
    /// The account as the snapshot that offered the reset named it.
    pub account: &'a str,
    /// Whether a login's profile is the account's.
    pub owns: &'a dyn Fn(&Value) -> bool,
    /// Whether the logins are still the account's, checked again just before the redeem.
    pub current: &'a dyn Fn() -> bool,
}

/// Claude reset claims, however their requests travel. A claim's grant is pinned to its
/// organization and owner with its request id, so a retry never spends another grant or targets
/// another login; a redeem whose answer was lost blocks the same offering until it settles.
#[derive(Default)]
pub struct ResetClaims {
    matched_grants: Mutex<HashMap<String, MatchedGrant>>,
}

/// A grant matched for a claim, pinned to its organization and owner account so retries
/// with the same `request_id` never spend another grant or target another login.
#[derive(Debug, Clone)]
struct MatchedGrant {
    grant_id: String,
    organization_uuid: String,
    owner_identity: String,
    expiry: Option<DateTime<Utc>>,
    kind: Option<ResetCreditKind>,
    uncertain: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GrantSelection {
    Matched(String),
    NotLimited,
    Cooldown,
    NoCredit,
}

impl ResetClaims {
    /// Redeems the grant expiring at `expiry` of kind `kind` with the first of `logins` that is
    /// `owner`'s.
    pub(crate) fn claim<L: ResetClaimLogin>(
        &self,
        logins: impl IntoIterator<Item = L>,
        owner: &ClaimOwner<'_>,
        expiry: Option<DateTime<Utc>>,
        kind: Option<ResetCreditKind>,
        redeem_request_id: &str,
    ) -> ResetClaimOutcome {
        let redeem_request_id = redeem_request_id.trim();
        let claim_account = owner.account;
        if !is_valid_request_id(redeem_request_id) || claim_account.is_empty() || !(owner.current)()
        {
            return ResetClaimOutcome::Failed;
        }
        let mut matched = {
            let Ok(cache) = self.matched_grants.lock() else {
                return ResetClaimOutcome::Failed;
            };
            // A new UI request ID must not bypass an unresolved debit for this same offering.
            if cache.values().any(|grant| {
                grant.uncertain
                    && grant.owner_identity == claim_account
                    && grant.expiry == expiry
                    && grant.kind == kind
            }) {
                return ResetClaimOutcome::Uncertain;
            }
            cache.get(redeem_request_id).cloned()
        };
        if let Some(cached) = &matched {
            if cached.owner_identity != claim_account {
                return ResetClaimOutcome::Failed;
            }
            if cached.uncertain {
                return ResetClaimOutcome::Uncertain;
            }
        }

        // A token fingerprint identifies a credential generation, not an account. Verify each
        // login's server profile so renewed tokens can retry the pinned grant safely.
        for login in logins {
            let Some(organization_uuid) = organization_uuid(&login, owner) else {
                // Profile requests are read-only; an unusable login must not hide a later
                // renewed token for the same pinned owner and grant.
                continue;
            };
            if let Some(cached) = &matched {
                if cached.organization_uuid != organization_uuid {
                    continue;
                }
            } else {
                let Ok((status, body)) = login.fetch_reset_status() else {
                    crate::app_error!("provider:claude", "reset claim status request failed");
                    return ResetClaimOutcome::Failed;
                };
                if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                    continue;
                }
                if !status.is_success() || !body.is_object() {
                    crate::app_error!(
                        "provider:claude",
                        "reset claim status request returned HTTP {}",
                        status.as_u16()
                    );
                    return ResetClaimOutcome::Failed;
                }
                let grant_id = match select_grant(&body, expiry, kind, Utc::now()) {
                    GrantSelection::Matched(grant_id) => grant_id,
                    GrantSelection::NotLimited => return ResetClaimOutcome::NothingToReset,
                    GrantSelection::Cooldown => return ResetClaimOutcome::Cooldown,
                    GrantSelection::NoCredit => return ResetClaimOutcome::NoCredit,
                };
                let grant = MatchedGrant {
                    grant_id,
                    organization_uuid: organization_uuid.clone(),
                    owner_identity: claim_account.to_owned(),
                    expiry,
                    kind,
                    uncertain: false,
                };
                let Ok(mut cache) = self.matched_grants.lock() else {
                    return ResetClaimOutcome::Failed;
                };
                if cache.len() >= 256 {
                    cache.retain(|_, grant| grant.uncertain);
                    if cache.len() >= 256 {
                        return ResetClaimOutcome::Failed;
                    }
                }
                cache.insert(redeem_request_id.to_owned(), grant.clone());
                matched = Some(grant);
            }
            // The login may have switched while the read-only requests were in flight.
            if !(owner.current)() {
                return ResetClaimOutcome::Failed;
            }
            let Some(grant) = &matched else {
                return ResetClaimOutcome::Failed;
            };
            let Ok((status, body)) = login.redeem_reset_credit(
                &grant.organization_uuid,
                &grant.grant_id,
                redeem_request_id,
            ) else {
                self.mark_uncertain(redeem_request_id);
                crate::app_error!("provider:claude", "reset claim redeem request failed");
                return ResetClaimOutcome::Uncertain;
            };
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                continue;
            }
            let (outcome, uncertain) = outcome_from_redeem(status, &body);
            if uncertain {
                self.mark_uncertain(redeem_request_id);
            }
            if outcome == ResetClaimOutcome::Failed {
                crate::app_error!(
                    "provider:claude",
                    "reset claim redeem returned an unsupported response (HTTP {})",
                    status.as_u16()
                );
            }
            return outcome;
        }
        ResetClaimOutcome::Failed
    }

    fn mark_uncertain(&self, redeem_request_id: &str) {
        if let Ok(mut cache) = self.matched_grants.lock() {
            if let Some(entry) = cache.get_mut(redeem_request_id) {
                entry.uncertain = true;
            }
        }
    }
}

/// The organization of a login that is `owner`'s; none when it is not, or cannot say.
fn organization_uuid(login: &impl ResetClaimLogin, owner: &ClaimOwner<'_>) -> Option<String> {
    let Ok((status, body)) = login.fetch_profile() else {
        crate::app_error!("provider:claude", "reset claim profile request failed");
        return None;
    };
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return None;
    }
    if !status.is_success() {
        crate::app_error!(
            "provider:claude",
            "reset claim profile request returned HTTP {}",
            status.as_u16()
        );
        return None;
    }
    if !(owner.owns)(&body) {
        return None;
    }
    let uuid = extract_organization_uuid(&body);
    if uuid.is_none() {
        crate::app_error!(
            "provider:claude",
            "reset claim profile missing organization UUID"
        );
    }
    uuid
}

/// The official provider's claims: as the local Claude Code login, sent by OpenQuota.
pub struct ClaudeResetClaimService {
    client: ClaudeClient,
    claims: ResetClaims,
}

/// A local Claude Code login, whose requests OpenQuota sends with its own token.
struct LocalLogin<'a> {
    client: &'a ClaudeClient,
    config: &'a ClaudeOAuthConfig,
    token: String,
}

impl ResetClaimLogin for LocalLogin<'_> {
    fn fetch_profile(&self) -> Result<(StatusCode, Value), ()> {
        self.client
            .fetch_profile(&self.token, self.config)
            .map_err(|_| ())
    }

    fn fetch_reset_status(&self) -> Result<(StatusCode, Value), ()> {
        self.client
            .fetch_reset_status(&self.token, self.config)
            .map_err(|_| ())
    }

    fn redeem_reset_credit(
        &self,
        organization_uuid: &str,
        grant_id: &str,
        request_id: &str,
    ) -> Result<(StatusCode, Value), ()> {
        self.client
            .redeem_reset_credit(
                &self.token,
                self.config,
                organization_uuid,
                grant_id,
                request_id,
            )
            .map_err(|_| ())
    }
}

impl ClaudeResetClaimService {
    pub fn new() -> Result<Self, super::ClaudeError> {
        let client =
            ClaudeClient::new_no_redirect()?.for_provider("claude", config::settings_path());
        Ok(Self {
            client,
            claims: ResetClaims::default(),
        })
    }

    pub fn claim(
        &self,
        expiry: Option<DateTime<Utc>>,
        kind: Option<ResetCreditKind>,
        claim_account: &str,
        redeem_request_id: &str,
    ) -> ResetClaimOutcome {
        let scope = ClaudeCredentialScope::Standard;
        let current = || identity_for_scope(&scope).as_deref() == Some(claim_account);
        if claim_account.is_empty() || !current() {
            return ResetClaimOutcome::Failed;
        }
        let config = match oauth_config() {
            Ok(config) => config,
            Err(_) => {
                crate::app_error!("provider:claude", "reset claim has invalid OAuth settings");
                return ResetClaimOutcome::Failed;
            }
        };
        let logins = load_candidates(&scope)
            .into_iter()
            .filter(|candidate| !candidate.inference_only && candidate.has_profile_scope())
            .filter_map(|candidate| {
                Some(LocalLogin {
                    client: &self.client,
                    config: &config,
                    token: candidate.access_token()?.to_owned(),
                })
            })
            .collect::<Vec<_>>();
        if logins.is_empty() {
            crate::app_error!("provider:claude", "reset claim has no usable credentials");
            return ResetClaimOutcome::Failed;
        }
        let owns = |profile: &Value| profile_matches_identity(profile, claim_account);
        let owner = ClaimOwner {
            account: claim_account,
            owns: &owns,
            current: &current,
        };
        self.claims
            .claim(logins, &owner, expiry, kind, redeem_request_id)
    }
}

fn is_valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn extract_organization_uuid(profile: &Value) -> Option<String> {
    let raw = profile.pointer("/organization/uuid")?.as_str()?.trim();
    is_valid_uuid(raw).then(|| raw.to_ascii_lowercase())
}

fn is_valid_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    let bytes = value.as_bytes();
    let dashes = [8, 13, 18, 23];
    for (index, &byte) in bytes.iter().enumerate() {
        if dashes.contains(&index) {
            if byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    !value.bytes().all(|byte| byte == b'0' || byte == b'-')
}

fn select_grant(
    body: &Value,
    expiry: Option<DateTime<Utc>>,
    kind: Option<ResetCreditKind>,
    now: DateTime<Utc>,
) -> GrantSelection {
    let Some(block) = body.get("cedar_ember").filter(|value| value.is_object()) else {
        return GrantSelection::NoCredit;
    };
    if block.get("eligible").and_then(Value::as_bool) != Some(true) {
        return GrantSelection::NoCredit;
    }
    if block
        .get("cooldown_until")
        .and_then(parse_timestamp)
        .is_some_and(|until| until > now)
    {
        return GrantSelection::Cooldown;
    }
    let Some(grants) = block.get("grants").and_then(Value::as_array) else {
        return GrantSelection::NoCredit;
    };
    let at_limit = block
        .get("at_limit")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let next_grant_id = block
        .get("next_grant_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let mut matched_requires_limit = false;
    for grant in grants {
        let Some(id) = grant
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| is_valid_grant_id(id))
        else {
            continue;
        };
        if grant.get("paused").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let left = grant
            .get("resets_left")
            .and_then(|value| {
                value
                    .as_f64()
                    .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            })
            .filter(|value| value.is_finite() && *value >= 1.0);
        if left.is_none() {
            continue;
        }
        if grant
            .get("starts_at")
            .and_then(parse_timestamp)
            .is_some_and(|start| start > now)
        {
            continue;
        }
        let ends_at = grant.get("ends_at").and_then(parse_timestamp);
        if ends_at.is_some_and(|end| end <= now) {
            continue;
        }
        if !same_moment(ends_at, expiry) {
            continue;
        }
        if let Some(expected_kind) = kind {
            if classify_reset_kind(grant) != expected_kind {
                continue;
            }
        }
        if let Some(next) = next_grant_id {
            if id != next {
                continue;
            }
        }
        if grant.get("usable_now").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        if grant
            .get("blocking")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
        {
            continue;
        }
        if grant.get("use_requires_limit").and_then(Value::as_bool) == Some(true) && !at_limit {
            matched_requires_limit = true;
            continue;
        }
        return GrantSelection::Matched(id.to_owned());
    }
    if matched_requires_limit {
        GrantSelection::NotLimited
    } else {
        GrantSelection::NoCredit
    }
}

fn parse_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    if let Some(text) = value.as_str() {
        return DateTime::parse_from_rfc3339(text.trim())
            .ok()
            .map(|date| date.to_utc())
            .or_else(|| {
                chrono::NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%dT%H:%M:%S%.f")
                    .ok()
                    .map(|date| date.and_utc())
            });
    }
    let seconds = value.as_f64().filter(|value| value.is_finite())?;
    let seconds = if seconds.abs() < 10_000_000_000.0 {
        seconds
    } else {
        seconds / 1000.0
    };
    DateTime::from_timestamp_millis((seconds * 1_000.0).round() as i64)
}

/// Maps Anthropic's `/api/organizations/{org}/reset_rate_limits` response to an outcome and
/// whether the server outcome is uncertain (and must block retries with the same request ID).
fn outcome_from_redeem(status: StatusCode, body: &Value) -> (ResetClaimOutcome, bool) {
    if !status.is_success() {
        return (ResetClaimOutcome::Uncertain, true);
    }
    let reason = body.get("reason").and_then(Value::as_str);
    if matches!(reason, Some("stamp_indeterminate" | "reset_unconfirmed")) {
        return (ResetClaimOutcome::Uncertain, true);
    }
    match body.get("result").and_then(Value::as_str) {
        Some("reset" | "already_used") => (ResetClaimOutcome::Success, false),
        Some("not_limited") => (ResetClaimOutcome::NothingToReset, false),
        Some("cooldown") => (ResetClaimOutcome::Cooldown, false),
        Some("ineligible") => {
            let outcome = match reason {
                Some("no_grant" | "unknown_grant" | "not_next_grant") => {
                    ResetClaimOutcome::NoCredit
                }
                _ => ResetClaimOutcome::Failed,
            };
            (outcome, false)
        }
        Some("unavailable") => (ResetClaimOutcome::Failed, false),
        _ => (ResetClaimOutcome::Uncertain, true),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use reqwest::StatusCode;
    use serde_json::json;

    use crate::models::{ResetClaimOutcome, ResetCreditKind};

    use super::{
        extract_organization_uuid, is_valid_request_id, outcome_from_redeem, select_grant,
        GrantSelection,
    };

    #[test]
    fn validates_request_ids_and_organization_uuids() {
        assert!(is_valid_request_id("550e8400-e29b-41d4-a716-446655440000"));
        assert!(!is_valid_request_id(""));
        assert!(!is_valid_request_id("bad/id"));
        assert!(!is_valid_request_id(&"a".repeat(65)));

        assert_eq!(
            extract_organization_uuid(&json!({
                "organization": {"uuid": "550e8400-e29b-41d4-a716-446655440000"}
            }))
            .as_deref(),
            Some("550e8400-e29b-41d4-a716-446655440000")
        );
        assert!(extract_organization_uuid(&json!({
            "organization": {"uuid": "../other"}
        }))
        .is_none());
        assert!(extract_organization_uuid(&json!({
            "organization": {"uuid": "00000000-0000-0000-0000-000000000000"}
        }))
        .is_none());
    }

    #[test]
    fn selects_only_the_matching_usable_next_grant() {
        let now = Utc.with_ymd_and_hms(2026, 11, 11, 0, 0, 0).unwrap();
        let fable_expiry = Utc.with_ymd_and_hms(2026, 11, 17, 7, 59, 0).unwrap();
        let full_expiry = Utc.with_ymd_and_hms(2026, 12, 10, 22, 0, 0).unwrap();
        let body = json!({
            "cedar_ember": {
                "eligible": true,
                "at_limit": false,
                "next_grant_id": "fable_grant",
                "grants": [
                    {
                        "id": "fable_grant",
                        "resets_left": 1,
                        "ends_at": "2026-11-17T07:59:00+00:00",
                        "gives_back_weekly": true,
                        "clears": ["five_hour", "seven_day_overage_included"],
                        "paused": false,
                        "usable_now": true,
                        "use_requires_limit": false,
                        "blocking": []
                    },
                    {
                        "id": "full_grant",
                        "resets_left": 1,
                        "ends_at": "2026-12-10T22:00:00+00:00",
                        "gives_back_weekly": false,
                        "clears": ["five_hour", "seven_day"],
                        "paused": false,
                        "usable_now": true,
                        "use_requires_limit": false,
                        "blocking": []
                    }
                ]
            }
        });

        assert_eq!(
            select_grant(&body, Some(fable_expiry), Some(ResetCreditKind::Fable), now),
            GrantSelection::Matched("fable_grant".into())
        );
        // A grant that is not `next_grant_id` cannot be claimed out of order.
        assert_eq!(
            select_grant(&body, Some(full_expiry), Some(ResetCreditKind::Full), now),
            GrantSelection::NoCredit
        );
        // A mismatched kind is rejected even at the same expiry.
        assert_eq!(
            select_grant(&body, Some(fable_expiry), Some(ResetCreditKind::Full), now),
            GrantSelection::NoCredit
        );
    }

    #[test]
    fn enforces_limit_requirement_and_cooldown() {
        let now = Utc.with_ymd_and_hms(2026, 11, 11, 0, 0, 0).unwrap();
        let expiry = Utc.with_ymd_and_hms(2026, 11, 17, 7, 59, 0).unwrap();
        let requires_limit = json!({
            "cedar_ember": {
                "eligible": true,
                "at_limit": false,
                "next_grant_id": "grant_1",
                "grants": [{
                    "id": "grant_1",
                    "resets_left": 1,
                    "ends_at": "2026-11-17T07:59:00Z",
                    "clears": ["five_hour", "seven_day"],
                    "paused": false,
                    "usable_now": true,
                    "use_requires_limit": true,
                    "blocking": []
                }]
            }
        });
        assert_eq!(
            select_grant(&requires_limit, Some(expiry), None, now),
            GrantSelection::NotLimited
        );

        let cooldown = json!({
            "cedar_ember": {
                "eligible": true,
                "cooldown_until": "2026-11-11T01:00:00Z",
                "grants": []
            }
        });
        assert_eq!(
            select_grant(&cooldown, Some(expiry), None, now),
            GrantSelection::Cooldown
        );
    }

    #[test]
    fn maps_redeem_outcomes_and_flags_uncertain_responses() {
        assert_eq!(
            outcome_from_redeem(StatusCode::OK, &json!({"result": "reset"})),
            (ResetClaimOutcome::Success, false)
        );
        assert_eq!(
            outcome_from_redeem(StatusCode::OK, &json!({"result": "already_used"})),
            (ResetClaimOutcome::Success, false)
        );
        assert_eq!(
            outcome_from_redeem(StatusCode::OK, &json!({"result": "not_limited"})),
            (ResetClaimOutcome::NothingToReset, false)
        );
        assert_eq!(
            outcome_from_redeem(StatusCode::OK, &json!({"result": "cooldown"})),
            (ResetClaimOutcome::Cooldown, false)
        );
        assert_eq!(
            outcome_from_redeem(
                StatusCode::OK,
                &json!({"result": "ineligible", "reason": "not_next_grant"})
            ),
            (ResetClaimOutcome::NoCredit, false)
        );
        assert_eq!(
            outcome_from_redeem(
                StatusCode::OK,
                &json!({"result": "reset", "reason": "stamp_indeterminate"})
            ),
            (ResetClaimOutcome::Uncertain, true)
        );
        assert_eq!(
            outcome_from_redeem(StatusCode::BAD_GATEWAY, &json!({"result": "reset"})),
            (ResetClaimOutcome::Uncertain, true)
        );
    }
}
