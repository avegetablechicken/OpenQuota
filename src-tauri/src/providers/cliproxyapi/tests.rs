//! CLIProxyAPI against a fake management API: its credential list, and its relay answering each
//! upstream's official requests from fixtures.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
};

use chrono::TimeZone;
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

use super::{
    account_id, client::CliProxyApiError, config::SecretStore, definition, parse_provider_id,
    provider_id, CliProxyApiConfigInput, CliProxyApiProvider, CliProxyApiProviders, SIGN_IN_AGAIN,
};
use crate::models::{ProviderNoticeTone, ProviderSnapshot, ResetClaimOutcome, ResetCreditKind};
use crate::providers::{
    upstream_accounts::Upstream, ProviderRegistry, ResetCreditClaim, UsageProvider,
};

const KEY: &str = "management-secret";

#[derive(Default)]
struct MemoryStore(Mutex<HashMap<String, Vec<u8>>>);

impl SecretStore for MemoryStore {
    fn read(&self, account: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }

    fn write(&self, account: &str, value: &[u8]) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .insert(account.to_owned(), value.to_vec());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

/// What the fake relay answers an `api-call`: status, headers and body.
type Relay = dyn Fn(&Value) -> (u16, Value, String) + Send + Sync;

struct Fake {
    address: String,
    /// Every `api-call` body the fake received.
    calls: Arc<Mutex<Vec<Value>>>,
}

/// A management API answering `/v8/management/credentials` with `files`, and
/// `/v8/management/requests/api-call` with `relay`. Other paths and wrong keys get `status`.
fn fake(files: Value, relay: Arc<Relay>) -> Fake {
    fake_with_status(files, relay, None)
}

fn fake_with_status(files: Value, relay: Arc<Relay>, refusal: Option<(u16, String)>) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap_or_default().to_owned();
            let path = parts.next().unwrap_or_default().to_owned();
            let mut length = 0;
            let mut authorization = String::new();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                    break;
                }
                let (name, value) = header.split_once(':').unwrap_or_default();
                match name.trim().to_ascii_lowercase().as_str() {
                    "content-length" => length = value.trim().parse().unwrap_or(0),
                    "authorization" => authorization = value.trim().to_owned(),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let (status, answer) = if let Some((status, answer)) = refusal.clone() {
                (status, answer)
            } else if authorization != format!("Bearer {KEY}") {
                (401, json!({"error": "invalid management key"}).to_string())
            } else if method == "GET" && path == "/v8/management/credentials" {
                (200, json!({"files": files}).to_string())
            } else if method == "POST" && path == "/v8/management/requests/api-call" {
                let call: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                recorded.lock().unwrap().push(call.clone());
                let (status_code, header, body) = relay(&call);
                (
                    200,
                    json!({"status_code": status_code, "header": header, "body": body}).to_string(),
                )
            } else {
                (404, String::new())
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                )
                .as_bytes(),
            );
        }
    });
    Fake { address, calls }
}

struct Setup {
    providers: CliProxyApiProviders,
    _markers: TempDir,
}

fn setup(address: &str) -> Setup {
    let markers = tempdir().unwrap();
    let providers = CliProxyApiProviders::with_store(
        markers.path().to_owned(),
        Arc::new(MemoryStore::default()),
    );
    providers
        .save_config(
            &provider_id(1, Upstream::Codex),
            CliProxyApiConfigInput {
                address: format!("{address}/v1"),
                management_key: KEY.into(),
            },
        )
        .unwrap();
    Setup {
        providers,
        _markers: markers,
    }
}

impl Setup {
    fn card(&self, upstream: Upstream) -> &CliProxyApiProvider {
        let id = provider_id(1, upstream);
        self.providers
            .providers
            .iter()
            .find(|provider| provider.provider_id == id)
            .unwrap()
    }

    fn refresh(&self, upstream: Upstream) -> ProviderSnapshot {
        self.card(upstream).refresh().unwrap()
    }
}

fn header<'a>(call: &'a Value, name: &str) -> Option<&'a str> {
    call["header"][name].as_str()
}

fn codex_usage(session: f64) -> String {
    json!({
        "plan_type": "plus",
        "rate_limit": {
            "primary_window": {"used_percent": session, "limit_window_seconds": 18000, "reset_after_seconds": 600},
            "secondary_window": {"used_percent": 20, "limit_window_seconds": 604800, "reset_after_seconds": 6000}
        },
        "credits": {"balance": 5}
    })
    .to_string()
}

#[test]
fn provider_ids_name_each_servers_upstreams() {
    assert_eq!(provider_id(1, Upstream::Codex), "cliproxyapi@codex");
    assert_eq!(provider_id(3, Upstream::Grok), "cliproxyapi@grok-3");
    for server in 1..=4 {
        for upstream in Upstream::ALL {
            let id = provider_id(server, upstream);
            assert_eq!(parse_provider_id(&id), Some((server, upstream)), "{id}");
            assert_eq!(crate::providers::provider_family(&id), "cliproxyapi");
        }
    }
    for id in [
        "cliproxyapi",
        "cliproxyapi@codex-1",
        "cliproxyapi@codex-02",
        "cliproxyapi@codex-5",
        "cliproxyapi@gemini",
        "sub2api@2",
    ] {
        assert_eq!(parse_provider_id(id), None, "{id}");
    }
    assert_eq!(
        super::account_label("CLIProxyAPI · Antigravity · a@example.test"),
        Some("a@example.test")
    );
    assert_eq!(super::account_label("Sub2API · Codex · a"), None);
}

#[test]
fn each_card_defines_only_what_its_upstream_reports() {
    let suffixes = |upstream| {
        definition(&provider_id(1, upstream), "CLIProxyAPI", upstream)
            .metrics
            .into_iter()
            .map(|metric| metric.id.split_once('.').unwrap().1.to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        suffixes(Upstream::Codex),
        [
            "session",
            "weekly",
            "spark",
            "sparkWeekly",
            "rateLimitResets"
        ]
    );
    assert_eq!(
        suffixes(Upstream::Claude),
        ["session", "weekly", "sonnet", "fable", "rateLimitResets"]
    );
    assert_eq!(
        suffixes(Upstream::Antigravity),
        ["session", "weekly", "claude", "claudeWeekly"]
    );
    assert_eq!(suffixes(Upstream::Grok), ["weekly"]);

    let markers = tempdir().unwrap();
    let providers = CliProxyApiProviders::with_store(
        markers.path().to_owned(),
        Arc::new(MemoryStore::default()),
    );
    let mut runtimes = providers.runtimes();
    assert_eq!(runtimes.len(), 16);
    // Every card registers beside the official providers without clashing.
    runtimes.push(Arc::new(DefinitionOnly(
        crate::providers::codex::definition(),
    )));
    ProviderRegistry::new(runtimes).unwrap();
}

struct DefinitionOnly(crate::models::ProviderDefinition);

impl UsageProvider for DefinitionOnly {
    fn definition(&self) -> crate::models::ProviderDefinition {
        self.0.clone()
    }
    fn has_local_credentials(&self) -> bool {
        false
    }
    fn refresh(&self) -> Result<ProviderSnapshot, crate::providers::ProviderError> {
        unreachable!()
    }
}

#[test]
fn one_save_configures_every_upstreams_card_and_removal_clears_them() {
    let setup = setup("http://127.0.0.1:8317");
    for upstream in Upstream::ALL {
        let card = setup.card(upstream);
        assert!(card.has_local_credentials());
        assert_eq!(card.upstream_provider_id(), Some(upstream.provider_id()));
    }
    let state = setup.providers.config_state("cliproxyapi@grok").unwrap();
    assert!(state.configured);
    assert_eq!(state.address, "http://127.0.0.1:8317");
    assert_eq!(
        setup
            .providers
            .server_provider_ids("cliproxyapi@claude")
            .unwrap(),
        [
            "cliproxyapi@codex",
            "cliproxyapi@claude",
            "cliproxyapi@antigravity",
            "cliproxyapi@grok"
        ]
    );
    // Another server's cards are untouched.
    assert!(
        !setup
            .providers
            .config_state("cliproxyapi@codex-2")
            .unwrap()
            .configured
    );

    // Editing from another upstream's card edits the one connection; a blank key keeps it.
    setup
        .providers
        .save_config(
            "cliproxyapi@antigravity",
            CliProxyApiConfigInput {
                address: "http://127.0.0.1:8317/v8/management".into(),
                management_key: String::new(),
            },
        )
        .unwrap();
    assert!(setup.card(Upstream::Codex).has_local_credentials());

    setup.providers.delete_config("cliproxyapi@grok").unwrap();
    for upstream in Upstream::ALL {
        assert!(!setup.card(upstream).has_local_credentials());
        assert_eq!(setup.card(upstream).upstream_provider_id(), None);
    }
    assert!(
        !setup
            .providers
            .config_state("cliproxyapi@codex")
            .unwrap()
            .configured
    );
}

#[test]
fn the_same_server_and_key_cannot_be_added_twice() {
    let setup = setup("http://127.0.0.1:8317");
    let error = setup
        .providers
        .save_config(
            "cliproxyapi@codex-2",
            CliProxyApiConfigInput {
                address: "http://127.0.0.1:8317".into(),
                management_key: KEY.into(),
            },
        )
        .unwrap_err();
    assert_eq!(error.to_string(), CliProxyApiError::Duplicate.to_string());
    assert!(
        !setup
            .providers
            .config_state("cliproxyapi@codex-2")
            .unwrap()
            .configured
    );
    // Another key on the same server is another view of it.
    setup
        .providers
        .save_config(
            "cliproxyapi@codex-2",
            CliProxyApiConfigInput {
                address: "http://127.0.0.1:8317".into(),
                management_key: "other".into(),
            },
        )
        .unwrap();
    // Re-saving a server never counts itself as a duplicate.
    setup
        .providers
        .save_config(
            "cliproxyapi@codex",
            CliProxyApiConfigInput {
                address: "http://127.0.0.1:8317".into(),
                management_key: KEY.into(),
            },
        )
        .unwrap();
}

#[test]
fn codex_credentials_are_read_with_the_official_request_through_the_relay() {
    let fake = fake(
        json!([
            {"provider": "codex", "auth_index": "a", "email": "a@example.test",
             "id_token": {"chatgpt_account_id": "acct-a"}},
            {"provider": "codex", "auth_index": "b", "label": "Cooling",
             "unavailable": true, "status_message": "quota cooldown"},
            {"provider": "codex", "auth_index": "c", "disabled": true},
            {"provider": "claude", "auth_index": "d"},
        ]),
        Arc::new(|call: &Value| {
            let url = call["url"].as_str().unwrap();
            if url == crate::providers::codex::client::USAGE_URL {
                (
                    200,
                    json!({"Content-Type": ["application/json"]}),
                    codex_usage(10.0),
                )
            } else if url == crate::providers::codex::client::RESET_CREDITS_URL {
                (
                    200,
                    json!({}),
                    json!({"available_count": 2, "credits": [
                        {"status": "available", "expires_at": "2026-12-01T00:00:00Z"},
                        {"status": "consumed", "expires_at": "2026-11-30T00:00:00Z"}
                    ]})
                    .to_string(),
                )
            } else {
                (404, json!({}), String::new())
            }
        }),
    );
    let setup = setup(&fake.address);
    let snapshot = setup.refresh(Upstream::Codex);

    let accounts = snapshot.accounts.as_ref().unwrap();
    let names: Vec<_> = accounts
        .iter()
        .map(|account| account.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "CLIProxyAPI · Codex · a@example.test",
            "CLIProxyAPI · Codex · Cooling"
        ]
    );
    let first = &accounts[0].snapshot;
    assert_eq!(first.provider_id, "cliproxyapi@codex");
    assert_eq!(first.upstream_provider_id.as_deref(), Some("codex"));
    assert_eq!(first.plan.as_deref(), Some("Plus"));
    let quotas: Vec<_> = first
        .quotas
        .iter()
        .map(|quota| (quota.id.as_str(), quota.used_percent))
        .collect();
    assert_eq!(quotas, [("session", 10.0), ("weekly", 20.0)]);
    // Reset credits are read-only; Codex's other values are not this card's.
    let values: Vec<_> = first
        .value_metrics
        .iter()
        .map(|metric| metric.id.as_str())
        .collect();
    assert_eq!(values, ["sub2apiRateLimitResets"]);
    assert_eq!(
        first.value_metrics[0].expiries_at,
        [chrono::Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()]
    );
    // Offered as the official card offers it, for this credential's card.
    let credit = &first.value_metrics[0].reset_credits[0];
    assert!(credit.redeemable);
    assert_eq!(
        credit.claim_account.as_deref(),
        Some(accounts[0].id.as_str())
    );
    assert!(first.warnings.is_empty());
    // A credential CLIProxyAPI cannot use says why, though its usage was read.
    let cooling = &accounts[1].snapshot;
    assert_eq!(cooling.quotas.len(), 2);
    assert_eq!(
        cooling.warnings,
        ["CLIProxyAPI cannot use this credential now: quota cooldown"]
    );
    // The connection mirrors the first account.
    assert_eq!(snapshot.quotas, first.quotas);
    assert_eq!(snapshot.upstream_provider_id.as_deref(), Some("codex"));

    let calls = fake.calls.lock().unwrap();
    let usage: Vec<_> = calls
        .iter()
        .filter(|call| call["url"] == crate::providers::codex::client::USAGE_URL)
        .collect();
    assert_eq!(usage.len(), 2);
    let first_call = usage.iter().find(|call| call["auth_index"] == "a").unwrap();
    assert_eq!(first_call["method"], "GET");
    assert_eq!(header(first_call, "Authorization"), Some("Bearer $TOKEN$"));
    assert_eq!(header(first_call, "ChatGPT-Account-Id"), Some("acct-a"));
    assert!(calls
        .iter()
        .all(|call| call["auth_index"] != "c" && call["auth_index"] != "d"));
}

#[test]
fn claude_readings_keep_the_server_clock_offset_and_upstream_resets() {
    let date = (chrono::Utc::now() + chrono::Duration::seconds(120)).to_rfc2822();
    let fake = fake(
        json!([{"provider": "claude", "auth_index": "a", "email": "a@example.test"}]),
        Arc::new(move |call: &Value| {
            assert_eq!(header(call, "anthropic-beta"), Some("oauth-2025-04-20"));
            assert!(call["url"]
                .as_str()
                .unwrap()
                .starts_with("https://api.anthropic.com/api/oauth/usage?cedar_ember=1"));
            (
                200,
                json!({"Date": [date.clone()]}),
                include_str!("../claude/fixtures/usage.json").to_owned(),
            )
        }),
    );
    let setup = setup(&fake.address);
    let snapshot = setup.refresh(Upstream::Claude);
    let account = &snapshot.accounts.as_ref().unwrap()[0].snapshot;
    let ids: Vec<_> = account
        .quotas
        .iter()
        .map(|quota| quota.id.as_str())
        .collect();
    assert_eq!(&ids[..2], ["session", "weekly"]);
    let offset = account.quotas[0].clock_offset_seconds.unwrap();
    assert!((115..=125).contains(&offset), "{offset}");
    assert!(account
        .value_metrics
        .iter()
        .all(|metric| metric.id == "sub2apiRateLimitResets"));
}

#[test]
fn a_codex_reset_is_claimed_through_the_relay_and_a_retry_keeps_its_credit() {
    let lists = Arc::new(Mutex::new(0));
    let listed = lists.clone();
    let fake = fake(
        json!([{"provider": "codex", "auth_index": "a", "email": "a@example.test",
                "id_token": {"chatgpt_account_id": "acct-a"}}]),
        Arc::new(move |call: &Value| {
            assert_eq!(call["auth_index"], "a");
            assert_eq!(header(call, "Authorization"), Some("Bearer $TOKEN$"));
            assert_eq!(header(call, "ChatGPT-Account-Id"), Some("acct-a"));
            let url = call["url"].as_str().unwrap();
            if url == crate::providers::codex::client::RESET_CREDITS_URL {
                let mut count = listed.lock().unwrap();
                *count += 1;
                // The second list no longer has the credit the first claim matched.
                let credits = if *count == 1 {
                    json!([
                        {"id": "credit-early", "expires_at": "2026-12-01T00:00:00Z"},
                        {"id": "credit-late", "status": "available", "expires_at": "2026-12-05T00:00:00Z"}
                    ])
                } else {
                    json!([{"id": "credit-other", "expires_at": "2026-12-05T00:00:00Z"}])
                };
                (200, json!({}), json!({"credits": credits}).to_string())
            } else if url == crate::providers::codex::client::CONSUME_RESET_CREDIT_URL {
                assert_eq!(call["method"], "POST");
                let data: Value = serde_json::from_str(call["data"].as_str().unwrap()).unwrap();
                assert_eq!(data["credit_id"], "credit-late");
                assert_eq!(data["redeem_request_id"], "request-1");
                (200, json!({}), json!({"code": "reset"}).to_string())
            } else {
                (404, json!({}), String::new())
            }
        }),
    );
    let setup = setup(&fake.address);
    let expiry = chrono::Utc.with_ymd_and_hms(2026, 12, 5, 0, 0, 0).unwrap();
    let claim = |account: &str, request: &str| {
        setup
            .card(Upstream::Codex)
            .claim_reset_credit(&ResetCreditClaim {
                account: Some(account.into()),
                expires_at: Some(expiry),
                kind: None,
                request_id: request.into(),
            })
            .unwrap()
    };

    assert_eq!(
        claim(&account_id("a"), "request-1"),
        ResetClaimOutcome::Success
    );
    assert_eq!(
        claim(&account_id("a"), "request-1"),
        ResetClaimOutcome::Success
    );
    assert_eq!(
        *lists.lock().unwrap(),
        1,
        "a retry reuses the matched credit"
    );
    // A credential the server no longer lists is not claimed for.
    let calls = fake.calls.lock().unwrap().len();
    assert_eq!(
        claim(&account_id("gone"), "request-2"),
        ResetClaimOutcome::Failed
    );
    assert_eq!(fake.calls.lock().unwrap().len(), calls);
}

#[test]
fn a_claude_reset_is_matched_and_redeemed_through_the_relay() {
    const ORGANIZATION: &str = "550e8400-e29b-41d4-a716-446655440000";
    let fake = fake(
        json!([{"provider": "claude", "auth_index": "c", "email": "c@example.test"}]),
        Arc::new(move |call: &Value| {
            assert_eq!(call["auth_index"], "c");
            assert_eq!(header(call, "Authorization"), Some("Bearer $TOKEN$"));
            let url = call["url"].as_str().unwrap();
            if url == "https://api.anthropic.com/api/oauth/profile" {
                let profile = json!({"account": {"uuid": "account-c"},
                                     "organization": {"uuid": ORGANIZATION}});
                (200, json!({}), profile.to_string())
            } else if url == "https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1"
            {
                let status = json!({"cedar_ember": {
                    "eligible": true, "at_limit": true, "next_grant_id": "grant-a",
                    "grants": [{"id": "grant-a", "resets_left": 1, "usable_now": true,
                                "ends_at": "2099-01-01T00:00:00Z",
                                "clears": ["five_hour", "seven_day"]}]
                }});
                (200, json!({}), status.to_string())
            } else if url
                == format!(
                    "https://api.anthropic.com/api/organizations/{ORGANIZATION}/reset_rate_limits"
                )
            {
                assert_eq!(call["method"], "POST");
                let data: Value = serde_json::from_str(call["data"].as_str().unwrap()).unwrap();
                assert_eq!(data["grant_id"], "grant-a");
                assert_eq!(data["request_id"], "request-1");
                (200, json!({}), json!({"result": "reset"}).to_string())
            } else {
                (404, json!({}), String::new())
            }
        }),
    );
    let setup = setup(&fake.address);
    let claim = |kind, request: &str| {
        setup
            .card(Upstream::Claude)
            .claim_reset_credit(&ResetCreditClaim {
                account: Some(account_id("c")),
                expires_at: Some(chrono::Utc.with_ymd_and_hms(2099, 1, 1, 0, 0, 0).unwrap()),
                kind: Some(kind),
                request_id: request.into(),
            })
            .unwrap()
    };

    assert_eq!(
        claim(ResetCreditKind::Full, "request-1"),
        ResetClaimOutcome::Success
    );
    // A grant of another kind than the one offered is not redeemed.
    let redeems = |calls: &[Value]| calls.iter().filter(|call| call["method"] == "POST").count();
    assert_eq!(redeems(&fake.calls.lock().unwrap()), 1);
    assert_eq!(
        claim(ResetCreditKind::Fable, "request-2"),
        ResetClaimOutcome::NoCredit
    );
    assert_eq!(redeems(&fake.calls.lock().unwrap()), 1);
}

#[test]
fn antigravity_and_grok_readings_use_their_official_parsers() {
    let reset = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    let summary = json!({"response": {"groups": [{"buckets": [
        {"bucketId": "3p-weekly", "remainingFraction": 0.5},
        {"bucketId": "gemini-5h", "remainingFraction": 0.8, "resetTime": reset},
    ]}]}})
    .to_string();
    let now = chrono::Utc::now();
    let credits = include_str!("../grok/fixtures/credits.json")
        .replace(
            "2026-06-30T21:36:52.140114+00:00",
            &(now - chrono::Duration::days(1)).to_rfc3339(),
        )
        .replace(
            "2026-07-07T21:36:52.140114+00:00",
            &(now + chrono::Duration::days(6)).to_rfc3339(),
        );
    let fake = fake(
        json!([
            {"provider": "antigravity", "auth_index": "g", "email": "g@example.test"},
            {"provider": "xai", "auth_index": "x", "email": "x@example.test"},
        ]),
        Arc::new(move |call: &Value| {
            let url = call["url"].as_str().unwrap();
            if url.ends_with(":retrieveUserQuotaSummary") {
                assert_eq!(call["method"], "POST");
                assert_eq!(call["data"], "{}");
                (200, json!({}), summary.clone())
            } else if url.contains("/v1/billing") {
                assert_eq!(header(call, "X-XAI-Token-Auth"), Some("xai-grok-cli"));
                (200, json!({}), credits.clone())
            } else {
                (200, json!({}), "{}".to_owned())
            }
        }),
    );
    let setup = setup(&fake.address);

    let antigravity = setup.refresh(Upstream::Antigravity);
    let account = &antigravity.accounts.as_ref().unwrap()[0].snapshot;
    let ids: Vec<_> = account
        .quotas
        .iter()
        .map(|quota| quota.id.as_str())
        .collect();
    // The Gemini pool's window is the card's Session, as the shared metrics name it.
    assert_eq!(ids, ["session", "claudeWeekly"]);
    assert_eq!(account.quotas[0].used_percent, 20.0);

    let grok = setup.refresh(Upstream::Grok);
    let accounts = grok.accounts.as_ref().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].name, "CLIProxyAPI · Grok · x@example.test");
    assert_eq!(accounts[0].snapshot.quotas[0].id, "weekly");
    assert_eq!(accounts[0].snapshot.quotas[0].used_percent, 99.0);
}

#[test]
fn a_failed_reading_keeps_the_last_one_and_says_why() {
    let refused = Arc::new(AtomicBool::new(false));
    let refusing = refused.clone();
    let fake = fake(
        json!([
            {"provider": "codex", "auth_index": "a", "email": "a@example.test"},
            {"provider": "codex", "auth_index": "b", "email": "b@example.test"},
        ]),
        Arc::new(move |call: &Value| {
            let url = call["url"].as_str().unwrap();
            if url != crate::providers::codex::client::USAGE_URL {
                return (404, json!({}), String::new());
            }
            if call["auth_index"] == "a" && refusing.load(Ordering::SeqCst) {
                (401, json!({}), "{}".to_owned())
            } else if call["auth_index"] == "b" && refusing.load(Ordering::SeqCst) {
                (500, json!({}), "oops".to_owned())
            } else {
                (200, json!({}), codex_usage(30.0))
            }
        }),
    );
    let setup = setup(&fake.address);
    setup.refresh(Upstream::Codex);
    refused.store(true, Ordering::SeqCst);
    let snapshot = setup.refresh(Upstream::Codex);
    let accounts = snapshot.accounts.as_ref().unwrap();
    assert_eq!(accounts.len(), 2);
    for account in accounts {
        assert_eq!(
            account.snapshot.quotas[0].used_percent, 30.0,
            "{}",
            account.name
        );
    }
    assert_eq!(accounts[0].snapshot.warnings, [SIGN_IN_AGAIN]);
    assert_eq!(
        accounts[1].snapshot.warnings,
        ["ChatGPT usage request failed (HTTP 500)."]
    );

    // A new connection does not keep the old one's readings.
    setup
        .providers
        .save_config(
            "cliproxyapi@codex",
            CliProxyApiConfigInput {
                address: fake.address.clone(),
                management_key: String::new(),
            },
        )
        .unwrap();
    let snapshot = setup.refresh(Upstream::Codex);
    let account = &snapshot.accounts.as_ref().unwrap()[0].snapshot;
    assert!(account.quotas.is_empty());
    assert_eq!(account.warnings, [SIGN_IN_AGAIN]);
}

#[test]
fn an_upstream_without_credentials_reads_as_a_warning() {
    let fake = fake(
        json!([{"provider": "codex", "auth_index": "a"}]),
        Arc::new(|_: &Value| (200, json!({}), "{}".to_owned())),
    );
    let setup = setup(&fake.address);
    let snapshot = setup.refresh(Upstream::Grok);
    assert_eq!(snapshot.accounts.as_deref(), Some(&[][..]));
    assert_eq!(snapshot.upstream_provider_id.as_deref(), Some("grok"));
    assert_eq!(snapshot.notices.len(), 1);
    assert_eq!(snapshot.notices[0].tone, ProviderNoticeTone::Warning);
    assert_eq!(
        snapshot.notices[0].message,
        "This CLIProxyAPI server has no enabled Grok credentials."
    );
}

#[test]
fn management_refusals_reach_the_card_worded_as_cliproxyapis() {
    let relay: Arc<Relay> = Arc::new(|_: &Value| (200, json!({}), "{}".to_owned()));
    let off = fake_with_status(json!([]), relay.clone(), Some((404, String::new())));
    let error = setup(&off.address)
        .card(Upstream::Codex)
        .refresh()
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        CliProxyApiError::ManagementUnavailable.to_string()
    );

    let refused = fake_with_status(
        json!([]),
        relay,
        Some((401, json!({"error": "bad key"}).to_string())),
    );
    let error = setup(&refused.address)
        .card(Upstream::Codex)
        .refresh()
        .unwrap_err();
    assert_eq!(error.to_string(), "CLIProxyAPI refused the management key.");
    assert_eq!(
        error.kind(),
        crate::models::ProviderErrorKind::Authentication
    );

    let markers = tempdir().unwrap();
    let unconfigured = CliProxyApiProviders::with_store(
        markers.path().to_owned(),
        Arc::new(MemoryStore::default()),
    );
    let error = unconfigured.runtimes()[0].refresh().unwrap_err();
    assert_eq!(
        error.to_string(),
        "Configure the CLIProxyAPI server in Customize."
    );
}

#[test]
fn configured_cliproxyapi_exposes_management_dashboard_link() {
    let markers = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let providers = CliProxyApiProviders::with_store(markers.path().to_owned(), store.clone());
    let codex_id = provider_id(1, Upstream::Codex);
    let claude_id = provider_id(1, Upstream::Claude);

    assert_eq!(
        providers
            .runtimes()
            .into_iter()
            .find(|runtime| runtime.definition().id == codex_id)
            .unwrap()
            .dynamic_links(),
        Some(Vec::new())
    );

    providers
        .save_config(
            &codex_id,
            CliProxyApiConfigInput {
                address: "http://127.0.0.1:8317/v8/management".into(),
                management_key: KEY.into(),
            },
        )
        .unwrap();

    let expected = Some(vec![crate::models::ProviderLink::new(
        "Dashboard",
        "http://127.0.0.1:8317/management.html",
    )]);
    for id in [&codex_id, &claude_id] {
        let runtime = providers
            .runtimes()
            .into_iter()
            .find(|runtime| runtime.definition().id == *id)
            .unwrap();
        assert_eq!(runtime.dynamic_links(), expected);
    }

    // Reloading from the marker file keeps the Dashboard link without touching the secret store.
    let reloaded = CliProxyApiProviders::with_store(markers.path().to_owned(), store);
    assert_eq!(
        reloaded
            .runtimes()
            .into_iter()
            .find(|runtime| runtime.definition().id == codex_id)
            .unwrap()
            .dynamic_links(),
        expected
    );

    reloaded.delete_config(&codex_id).unwrap();
    assert_eq!(
        reloaded
            .runtimes()
            .into_iter()
            .find(|runtime| runtime.definition().id == codex_id)
            .unwrap()
            .dynamic_links(),
        Some(Vec::new())
    );
}
