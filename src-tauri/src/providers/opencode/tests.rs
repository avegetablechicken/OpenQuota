use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use chrono::{TimeZone, Utc};
use rusqlite::{params, Connection};
use tempfile::tempdir;

use crate::{
    models::{MetricSection, ProviderErrorKind},
    pricing::{ModelPricing, ModelRates, PricingCatalog, PricingStore, PricingSupplement},
    providers::{local_usage::card_usage::DailyUsageAccumulator, UsageProvider},
};

use super::{
    client::OpenCodeClient, database::has_hosted_usage, definition, paths::OpenCodePaths,
    scanner::OpenCodeUsageScanner, OpenCodeError, OpenCodeProvider,
};

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 7, 18, 12, 0, 0).unwrap()
}

fn timestamp() -> i64 {
    Utc.with_ymd_and_hms(2026, 7, 18, 10, 0, 0)
        .unwrap()
        .timestamp_millis()
}

fn pricing() -> ModelPricing {
    ModelPricing::new(
        PricingSupplement::default(),
        PricingCatalog {
            entries: HashMap::from([("priced-model".into(), ModelRates::new(1.0, 2.0))]),
            retrieved_at: None,
        },
        PricingCatalog::default(),
    )
}

fn pricing_store(directory: &Path) -> Arc<PricingStore> {
    Arc::new(PricingStore::new(directory.join("pricing")).unwrap())
}

fn test_client(url: &str) -> OpenCodeClient {
    OpenCodeClient::for_test(url, Duration::from_secs(1))
}

#[test]
fn missing_go_subscription_is_reported_as_permission() {
    let error: crate::providers::ProviderError = OpenCodeError::GoSubscriptionRequired.into();

    assert_eq!(error.kind(), ProviderErrorKind::Permission);
    assert_eq!(error.to_string(), "OpenCode Go subscription required.");
}

#[test]
fn go_usage_rate_limit_is_reported_as_rate_limited() {
    let error: crate::providers::ProviderError = OpenCodeError::RequestFailed(429).into();

    assert_eq!(error.kind(), ProviderErrorKind::RateLimited);
}

#[test]
fn go_usage_server_failure_is_reported_as_network_error() {
    let error: crate::providers::ProviderError = OpenCodeError::RequestFailed(503).into();

    assert_eq!(error.kind(), ProviderErrorKind::Network);
}

fn create_database(path: &Path, with_parts: bool) -> Connection {
    let connection = Connection::open(path).unwrap();
    connection
        .execute("CREATE TABLE session (id TEXT PRIMARY KEY)", [])
        .unwrap();
    connection
        .execute(
            "CREATE TABLE message (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                data TEXT NOT NULL
            )",
            [],
        )
        .unwrap();
    if with_parts {
        connection
            .execute(
                "CREATE TABLE part (
                    id TEXT PRIMARY KEY,
                    message_id TEXT NOT NULL,
                    session_id TEXT NOT NULL,
                    time_created INTEGER NOT NULL,
                    data TEXT NOT NULL
                )",
                [],
            )
            .unwrap();
    }
    connection
}

fn insert_message(
    connection: &Connection,
    session_id: &str,
    message_id: &str,
    time_created: i64,
    data: &str,
) {
    connection
        .execute(
            "INSERT OR IGNORE INTO session (id) VALUES (?1)",
            [session_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO message (id, session_id, time_created, data)
             VALUES (?1, ?2, ?3, ?4)",
            params![message_id, session_id, time_created, data],
        )
        .unwrap();
}

fn exact_message(provider: &str, model: &str, cost: f64, input: u64, output: u64) -> String {
    serde_json::json!({
        "role": "assistant",
        "providerID": provider,
        "modelID": model,
        "cost": cost,
        "tokens": {
            "total": input + output,
            "input": input,
            "output": output,
            "reasoning": 0,
            "cache": {"read": 0, "write": 0}
        }
    })
    .to_string()
}

fn scan(paths: Vec<PathBuf>) -> super::scanner::OpenCodeUsageScan {
    OpenCodeUsageScanner::for_paths(paths.clone())
        .scan_paths(paths, now(), &pricing())
        .unwrap()
        .unwrap()
}

fn scan_card(path: &Path, card_id: &str) -> crate::models::UsageHistory {
    let scanner = OpenCodeUsageScanner::for_paths(vec![path.to_path_buf()]);
    let mut accumulator = DailyUsageAccumulator::default();
    assert!(scanner
        .scan_into(now(), &pricing(), card_id, &mut accumulator)
        .unwrap());
    accumulator.build(now(), "test")
}

#[test]
fn definition_exposes_the_complete_metric_contract() {
    let definition = definition();
    assert_eq!(definition.id, "opencode");
    assert_eq!(definition.display_name, "OpenCode");
    assert_eq!(
        definition
            .metrics
            .iter()
            .map(|metric| metric.id.as_str())
            .collect::<Vec<_>>(),
        [
            "opencode.session",
            "opencode.weekly",
            "opencode.monthly",
            "opencode.trend",
            "opencode.today",
            "opencode.yesterday",
            "opencode.last30",
        ]
    );
    assert!(definition.metrics[..4]
        .iter()
        .all(|metric| metric.default_section == MetricSection::AlwaysVisible));
    assert!(definition.metrics[4..]
        .iter()
        .all(|metric| metric.default_section == MetricSection::OnDemand));
    assert!(definition
        .metrics
        .iter()
        .all(|metric| !metric.default_pinned));
    assert!(definition.metrics[0].source.session_window());
}

#[test]
fn multiple_databases_are_merged_and_duplicate_messages_count_once() {
    let directory = tempdir().unwrap();
    let first_path = directory.path().join("opencode.db");
    let second_path = directory.path().join("opencode-next.db");
    let first = create_database(&first_path, false);
    insert_message(
        &first,
        "session-1",
        "message-shared",
        timestamp(),
        &exact_message("opencode-go", "priced-model", 1.0, 100, 0),
    );
    drop(first);

    let second = create_database(&second_path, false);
    insert_message(
        &second,
        "session-1",
        "message-shared",
        timestamp(),
        &exact_message("opencode-go", "priced-model", 2.0, 200, 0),
    );
    insert_message(
        &second,
        "session-2",
        "message-unique",
        timestamp() + 1_000,
        &exact_message("opencode", "priced-model", 3.0, 300, 0),
    );
    drop(second);

    let result = scan(vec![first_path, second_path]);
    let today = result.usage.today.unwrap();
    assert_eq!(today.tokens, 500);
    assert_eq!(today.estimated_cost_usd, Some(5.0));
    assert!(!today.cost_estimated);
}

#[test]
fn provider_ids_route_direct_usage_without_leaking_into_opencode() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, false);
    for (message, provider, model, cost, tokens) in [
        ("hosted", "opencode-go", "priced-model", 1.0, 100),
        ("claude", "anthropic", "claude-sonnet-4-6", 2.0, 200),
        ("openai", "openai", "gpt-5.4", 3.0, 300),
        ("codex", "openai-codex", "gpt-5.3-codex", 4.0, 400),
        ("unsupported", "google", "priced-model", 5.0, 500),
    ] {
        insert_message(
            &connection,
            "session",
            message,
            timestamp(),
            &exact_message(provider, model, cost, tokens, 0),
        );
    }
    drop(connection);

    let hosted = scan(vec![path.clone()]).usage.today.unwrap();
    assert_eq!(hosted.tokens, 100);
    assert_eq!(hosted.estimated_cost_usd, Some(1.0));

    let claude = scan_card(&path, "claude").today.unwrap();
    assert_eq!(claude.tokens, 200);
    assert_eq!(claude.estimated_cost_usd, Some(2.0));

    let codex = scan_card(&path, "codex").today.unwrap();
    assert_eq!(codex.tokens, 700);
    assert_eq!(codex.estimated_cost_usd, Some(7.0));
}

#[test]
fn message_totals_win_over_step_parts_without_double_counting() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, true);
    insert_message(
        &connection,
        "session-1",
        "message-1",
        timestamp(),
        &exact_message("opencode-go", "priced-model", 3.0, 100, 50),
    );
    connection
        .execute(
            "INSERT INTO part (id, message_id, session_id, time_created, data)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                "part-1",
                "message-1",
                "session-1",
                timestamp(),
                serde_json::json!({
                    "type": "step-finish",
                    "cost": 3.0,
                    "tokens": {
                        "total": 150,
                        "input": 100,
                        "output": 50,
                        "reasoning": 0,
                        "cache": {"read": 0, "write": 0}
                    }
                })
                .to_string()
            ],
        )
        .unwrap();
    drop(connection);

    let today = scan(vec![path]).usage.today.unwrap();
    assert_eq!(today.tokens, 150);
    assert_eq!(today.estimated_cost_usd, Some(3.0));
}

#[test]
fn step_parts_fill_missing_message_totals_exactly() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, true);
    insert_message(
        &connection,
        "session-1",
        "message-1",
        timestamp(),
        r#"{"role":"assistant","providerID":"opencode","modelID":"priced-model"}"#,
    );
    for (id, cost, input) in [("part-1", 1.25, 100_u64), ("part-2", 2.75, 200)] {
        connection
            .execute(
                "INSERT INTO part (id, message_id, session_id, time_created, data)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    id,
                    "message-1",
                    "session-1",
                    timestamp(),
                    serde_json::json!({
                        "type": "step-finish",
                        "cost": cost,
                        "tokens": {
                            "input": input,
                            "output": 0,
                            "reasoning": 0,
                            "cache": {"read": 0, "write": 0}
                        }
                    })
                    .to_string()
                ],
            )
            .unwrap();
    }
    drop(connection);

    let today = scan(vec![path]).usage.today.unwrap();
    assert_eq!(today.tokens, 300);
    assert_eq!(today.estimated_cost_usd, Some(4.0));
    assert!(!today.cost_estimated);
}

#[test]
fn epoch_second_rows_and_invalid_message_cost_fall_back_to_valid_parts() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, true);
    let epoch_seconds = timestamp().div_euclid(1_000);
    insert_message(
        &connection,
        "session-1",
        "message-1",
        epoch_seconds,
        r#"{
            "role":"assistant",
            "providerID":"opencode-go",
            "modelID":"priced-model",
            "cost":null
        }"#,
    );
    connection
        .execute(
            "INSERT INTO part (id, message_id, session_id, time_created, data)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                "part-1",
                "message-1",
                "session-1",
                epoch_seconds,
                serde_json::json!({
                    "type": "step-finish",
                    "cost": 1.5,
                    "tokens": {
                        "input": 100,
                        "output": 25,
                        "reasoning": 0,
                        "cache": {"read": 0, "write": 0}
                    }
                })
                .to_string()
            ],
        )
        .unwrap();
    drop(connection);

    assert!(has_hosted_usage(&path).unwrap());
    let result = scan(vec![path]);
    let today = result.usage.today.unwrap();
    assert_eq!(today.tokens, 125);
    assert_eq!(today.estimated_cost_usd, Some(1.5));
    assert!(!today.cost_estimated);
}

#[test]
fn missing_stored_cost_uses_pricing_and_marks_the_period_estimated() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, false);
    insert_message(
        &connection,
        "session-1",
        "message-1",
        timestamp(),
        r#"{
            "role":"assistant",
            "providerID":"opencode",
            "modelID":"priced-model",
            "tokens":{
                "total":1000000,
                "input":1000000,
                "output":0,
                "reasoning":0,
                "cache":{"read":0,"write":0}
            }
        }"#,
    );
    drop(connection);

    let today = scan(vec![path]).usage.today.unwrap();
    assert_eq!(today.estimated_cost_usd, Some(1.0));
    assert!(today.cost_estimated);
}

#[test]
fn exact_zero_cost_is_usage_but_unknown_cost_stays_visible_as_incomplete() {
    let directory = tempdir().unwrap();
    let exact_path = directory.path().join("opencode.db");
    let exact = create_database(&exact_path, false);
    insert_message(
        &exact,
        "session-1",
        "message-zero",
        timestamp(),
        &exact_message("opencode", "priced-model", 0.0, 100, 0),
    );
    drop(exact);
    let exact_usage = scan(vec![exact_path]).usage;
    assert_eq!(
        exact_usage.today.as_ref().unwrap().estimated_cost_usd,
        Some(0.0)
    );
    assert!(!exact_usage.today.unwrap().cost_estimated);

    let unknown_path = directory.path().join("opencode-next.db");
    let unknown = create_database(&unknown_path, false);
    insert_message(
        &unknown,
        "session-2",
        "message-unknown",
        timestamp(),
        r#"{
            "role":"assistant",
            "providerID":"opencode",
            "modelID":"unknown-model",
            "tokens":{"input":50,"output":10,"cache":{"read":0,"write":0}}
        }"#,
    );
    drop(unknown);
    let unknown_usage = scan(vec![unknown_path]).usage;
    let today = unknown_usage.today.unwrap();
    assert_eq!(today.tokens, 60);
    assert_eq!(today.estimated_cost_usd, None);
    assert!(!today.estimate_complete);
    assert_eq!(unknown_usage.unknown_models, ["unknown-model"]);
}

#[test]
fn model_names_route_opencode_sessions_across_all_model_family_cards_and_others() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, false);
    for (message, provider, model, cost, tokens) in [
        ("hosted", "opencode-go", "claude-sonnet-4-6", 1.0, 100),
        ("relay-claude", "my-relay", "claude-opus-4-7", 2.0, 200),
        ("relay-codex", "my-relay", "openai/gpt-5.4", 3.0, 300),
        ("relay-grok", "xai", "grok-4", 4.0, 400),
        ("relay-kimi", "custom-cn", "kimi-k2.5", 5.0, 500),
        ("relay-minimax", "anthropic", "MiniMax-M2.7", 6.0, 600),
        ("relay-zai", "anthropic", "glm-5.3-flash", 7.0, 700),
        (
            "antigravity",
            "google-antigravity",
            "gemini-3.6-flash",
            8.0,
            800,
        ),
        (
            "antigravity-claude",
            "google-antigravity",
            "claude-sonnet-4-6",
            1.5,
            150,
        ),
        ("other-deepseek", "openai", "deepseek-v4-flash", 9.0, 900),
        ("other-qwen", "ollama", "ollama/qwen3", 0.0, 1_000),
    ] {
        insert_message(
            &connection,
            "session",
            message,
            timestamp(),
            &exact_message(provider, model, cost, tokens, 0),
        );
    }
    drop(connection);

    let opencode = scan(vec![path.clone()]).usage;
    assert_eq!(opencode.today.as_ref().unwrap().tokens, 100);
    assert_eq!(
        opencode.today.as_ref().unwrap().estimated_cost_usd,
        Some(1.0)
    );
    let other = opencode.other_usage.unwrap().today.unwrap();
    assert_eq!(other.tokens, 1_900);
    assert_eq!(other.estimated_cost_usd, Some(9.0));

    for (card, expected_tokens, expected_cost) in [
        ("claude", 200, 2.0),
        ("codex", 300, 3.0),
        ("grok", 400, 4.0),
        ("kimi", 500, 5.0),
        ("minimax", 600, 6.0),
        ("zai", 700, 7.0),
        ("antigravity", 950, 9.5),
    ] {
        let today = scan_card(&path, card).today.unwrap();
        assert_eq!(today.tokens, expected_tokens, "{card}");
        assert_eq!(today.estimated_cost_usd, Some(expected_cost), "{card}");
    }
}

#[test]
fn missing_model_in_opencode_session_inherits_within_session_and_warns_as_unverified() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, false);
    insert_message(
        &connection,
        "s1",
        "m1",
        timestamp(),
        &serde_json::json!({
            "role": "assistant",
            "providerID": "anthropic",
            "modelID": "claude-sonnet-4-5",
            "tokens": { "input": 1000, "output": 100 }
        })
        .to_string(),
    );
    insert_message(
        &connection,
        "s1",
        "m2",
        timestamp() + 1_000,
        &serde_json::json!({
            "role": "assistant",
            "providerID": "anthropic",
            "tokens": { "input": 500, "output": 50 }
        })
        .to_string(),
    );
    insert_message(
        &connection,
        "s2",
        "m3",
        timestamp() + 2_000,
        &serde_json::json!({
            "role": "assistant",
            "providerID": "anthropic",
            "tokens": { "input": 200, "output": 20 }
        })
        .to_string(),
    );
    drop(connection);

    let scanner = OpenCodeUsageScanner::for_paths(vec![path]);
    let mut accumulator = DailyUsageAccumulator::default();
    assert!(scanner
        .scan_into(
            now(),
            &crate::pricing::test_bundled_pricing(),
            "claude",
            &mut accumulator
        )
        .unwrap());
    let warnings = accumulator.warnings();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("OpenCode"));
    assert!(warnings[0].contains("unverified"));

    let today = accumulator.build(now(), "test").today.unwrap();
    // m1 (1100) + m2 inherited (550) + m3 in separate session s2 (220, still Unattributed) = 1870.
    assert_eq!(today.tokens, 1_870);
    assert_eq!(today.unknown_models, ["Unattributed"]);
}

#[test]
fn data_only_message_schema_is_supported_and_orphans_are_ignored_when_sessions_exist() {
    let directory = tempdir().unwrap();
    let variant_path = directory.path().join("opencode-variant.db");
    let variant = Connection::open(&variant_path).unwrap();
    variant
        .execute(
            "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT)",
            [],
        )
        .unwrap();
    variant
        .execute(
            "INSERT INTO message (id, session_id, data) VALUES (?1, ?2, ?3)",
            params![
                "message-1",
                "session-1",
                serde_json::json!({
                    "role": "assistant",
                    "provider_id": "opencode",
                    "model_id": "priced-model",
                    "time_created": timestamp(),
                    "costUSD": 1.0,
                    "tokens": {"input": 10, "output": 5}
                })
                .to_string()
            ],
        )
        .unwrap();
    drop(variant);
    assert_eq!(scan(vec![variant_path]).usage.today.unwrap().tokens, 15);

    let orphan_path = directory.path().join("opencode-orphan.db");
    let orphan = create_database(&orphan_path, false);
    orphan
        .execute(
            "INSERT INTO message (id, session_id, time_created, data)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                "orphan",
                "missing-session",
                timestamp(),
                exact_message("opencode", "priced-model", 9.0, 900, 0)
            ],
        )
        .unwrap();
    drop(orphan);
    assert!(scan(vec![orphan_path]).usage.daily.is_empty());
}

#[test]
fn corrupt_missing_and_schema_drift_databases_do_not_blank_a_usable_source() {
    let directory = tempdir().unwrap();
    let good_path = directory.path().join("opencode.db");
    let good = create_database(&good_path, false);
    insert_message(
        &good,
        "session",
        "message",
        timestamp(),
        &exact_message("opencode", "priced-model", 1.0, 100, 0),
    );
    drop(good);

    let corrupt_path = directory.path().join("opencode-corrupt.db");
    fs::write(&corrupt_path, b"not a database").unwrap();
    let drift_path = directory.path().join("opencode-drift.db");
    let drift = Connection::open(&drift_path).unwrap();
    drift
        .execute("CREATE TABLE message (unexpected TEXT)", [])
        .unwrap();
    drop(drift);
    let missing_path = directory.path().join("opencode-missing.db");

    let result = scan(vec![corrupt_path, drift_path, missing_path, good_path]);
    assert_eq!(result.usage.today.unwrap().estimated_cost_usd, Some(1.0));
    assert_eq!(result.warnings.len(), 1);
    assert!(!result.warnings[0].contains(directory.path().to_string_lossy().as_ref()));
}

#[test]
fn all_present_unusable_databases_return_a_safe_typed_error() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    fs::write(&path, b"private-content-not-a-database").unwrap();
    let error = OpenCodeUsageScanner::for_paths(vec![path.clone()])
        .scan_paths(vec![path.clone()], now(), &pricing())
        .unwrap_err();
    assert_eq!(error, OpenCodeError::DatabaseUnreadable);
    assert!(!error.to_string().contains(path.to_string_lossy().as_ref()));
    assert!(!error.to_string().contains("private-content"));
}

#[test]
fn local_detection_requires_a_key_or_a_readable_hosted_usage_row() {
    let directory = tempdir().unwrap();
    let data_directory = directory.path();
    let paths = OpenCodePaths::for_data_directory(data_directory.to_path_buf());
    let provider = OpenCodeProvider::with_dependencies(
        paths.clone(),
        test_client("http://127.0.0.1:1"),
        pricing_store(data_directory),
        now(),
    );
    assert!(!provider.has_local_credentials());

    let empty = create_database(&data_directory.join("opencode.db"), false);
    drop(empty);
    assert!(!provider.has_local_credentials());

    let connection = Connection::open(data_directory.join("opencode.db")).unwrap();
    insert_message(
        &connection,
        "session",
        "message-without-cost",
        timestamp(),
        r#"{
            "role":"assistant",
            "providerID":"opencode",
            "modelID":"priced-model",
            "tokens":{"total":100,"input":100,"output":0}
        }"#,
    );
    assert!(!provider.has_local_credentials());
    insert_message(
        &connection,
        "session",
        "message",
        timestamp(),
        &exact_message("opencode", "priced-model", 0.0, 0, 0),
    );
    drop(connection);
    assert!(provider.has_local_credentials());
}

#[test]
fn malformed_auth_does_not_blank_valid_database_usage() {
    let directory = tempdir().unwrap();
    fs::write(directory.path().join("auth.json"), "secret invalid json").unwrap();
    let connection = create_database(&directory.path().join("opencode.db"), false);
    insert_message(
        &connection,
        "session",
        "message",
        timestamp(),
        &exact_message("opencode", "priced-model", 1.0, 100, 0),
    );
    drop(connection);
    let provider = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        test_client("http://127.0.0.1:1"),
        pricing_store(directory.path()),
        now(),
    );
    let state = service_refresh(provider, directory.path());
    assert_eq!(state.error_kind, Some(ProviderErrorKind::CredentialStorage));
    assert!(!state.error.unwrap().contains("secret"));
    let snapshot = state.snapshot.unwrap();
    assert_eq!(
        snapshot
            .usage_histories
            .local_device
            .unwrap()
            .today
            .unwrap()
            .estimated_cost_usd,
        Some(1.0)
    );
}

#[test]
fn absent_and_unreadable_sources_map_to_distinct_safe_categories() {
    let directory = tempdir().unwrap();
    let absent = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        test_client("http://127.0.0.1:1"),
        pricing_store(directory.path()),
        now(),
    )
    .refresh_local_usage()
    .unwrap()
    .unwrap();
    assert_eq!(absent, crate::providers::ScannedUsage::default());

    fs::write(directory.path().join("opencode.db"), b"corrupt").unwrap();
    let unreadable = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        test_client("http://127.0.0.1:1"),
        pricing_store(directory.path()),
        now(),
    )
    .refresh_local_usage()
    .unwrap()
    .unwrap_err();
    assert_eq!(unreadable.kind(), ProviderErrorKind::LocalData);
    assert!(!unreadable
        .to_string()
        .contains(directory.path().to_string_lossy().as_ref()));
}

#[test]
fn account_usage_endpoint_populates_quotas_without_local_history() {
    let directory = tempdir().unwrap();
    fs::write(
        directory.path().join("auth.json"),
        r#"{"opencode-go":{"type":"api","key":"secret-key"}}"#,
    )
    .unwrap();
    let body = serde_json::json!({
        "usage": {
            "rolling": {"percent": 31, "resetsAt": "2026-08-12T12:00:00Z", "status": "ok"},
            "weekly": {"percent": 100, "resetsAt": "2026-08-17T00:00:00Z", "status": "rate-limited"},
            "monthly": {"percent": 72, "resetsAt": "2026-09-05T00:00:00Z", "status": "ok"}
        }
    })
    .to_string();
    let url = crate::providers::test_http::serve_once(200, &[], &body);
    let export = crate::providers::test_http::serve_once(200, &[], &usage_export());
    let provider = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        OpenCodeClient::for_test_export(&url, &export, Duration::from_secs(1)),
        pricing_store(directory.path()),
        now(),
    );

    let state = service_refresh(provider, directory.path());
    assert!(state.error.is_none());
    let snapshot = state.snapshot.unwrap();

    assert_eq!(snapshot.plan.as_deref(), Some("Go"));
    let account = snapshot.usage_histories.account.as_ref().unwrap();
    assert_eq!(account.today.as_ref().unwrap().tokens, 11_928);
    assert_eq!(account.daily.len(), 2);
    assert_eq!(snapshot.quotas[0].used_percent, 31.0);
    assert_eq!(snapshot.quotas[1].used_percent, 100.0);
    assert_eq!(
        snapshot.usage_histories.local_device,
        Some(crate::models::UsageHistory::default())
    );
    let local_status = snapshot.usage_histories.local_device_status.unwrap();
    assert!(local_status.error.is_none());
    assert!(local_status.warnings.is_empty());
    assert!(snapshot.warnings.is_empty());
}

#[test]
fn unavailable_account_quota_keeps_local_history_and_explains_the_error() {
    let directory = tempdir().unwrap();
    fs::write(
        directory.path().join("auth.json"),
        r#"{"opencode-go":{"type":"api","key":"secret-key"}}"#,
    )
    .unwrap();
    let connection = create_database(&directory.path().join("opencode.db"), false);
    insert_message(
        &connection,
        "session",
        "message",
        timestamp(),
        &exact_message("opencode", "priced-model", 1.0, 100, 0),
    );
    drop(connection);
    let url = crate::providers::test_http::serve_once(
        403,
        &[],
        r#"{"type":"error","error":{"type":"EntitlementError","message":"OpenCode Go subscription required."}}"#,
    );
    let provider = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        test_client(&url),
        pricing_store(directory.path()),
        now(),
    );

    let state = service_refresh(provider, directory.path());
    assert_eq!(state.error_kind, Some(ProviderErrorKind::Permission));
    assert_eq!(
        state.error.as_deref(),
        Some("OpenCode Go subscription required.")
    );
    let snapshot = state.snapshot.unwrap();

    assert!(snapshot.plan.is_none());
    assert!(snapshot.quotas.is_empty());
    assert!(snapshot.usage_histories.local_device.is_some());
}

#[test]
fn empty_readable_database_does_not_hide_missing_go_subscription() {
    let directory = tempdir().unwrap();
    fs::write(
        directory.path().join("auth.json"),
        r#"{"opencode-go":{"type":"api","key":"secret-key"}}"#,
    )
    .unwrap();
    let connection = create_database(&directory.path().join("opencode.db"), false);
    drop(connection);
    let url = crate::providers::test_http::serve_once(
        403,
        &[],
        r#"{"type":"error","error":{"type":"EntitlementError","message":"OpenCode Go subscription required."}}"#,
    );
    let provider = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        test_client(&url),
        pricing_store(directory.path()),
        now(),
    );

    let error = provider.refresh().unwrap_err();

    assert_eq!(error.kind(), ProviderErrorKind::Permission);
    assert_eq!(error.to_string(), "OpenCode Go subscription required.");
}

#[test]
fn transient_account_quota_failure_is_propagated_with_local_history() {
    let directory = tempdir().unwrap();
    fs::write(
        directory.path().join("auth.json"),
        r#"{"opencode-go":{"type":"api","key":"secret-key"}}"#,
    )
    .unwrap();
    let connection = create_database(&directory.path().join("opencode.db"), false);
    insert_message(
        &connection,
        "session",
        "message",
        timestamp(),
        &exact_message("opencode", "priced-model", 1.0, 100, 0),
    );
    drop(connection);
    let url = crate::providers::test_http::serve_once(429, &[], r#"{"type":"error"}"#);
    let provider = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        test_client(&url),
        pricing_store(directory.path()),
        now(),
    );

    let state = service_refresh(provider, directory.path());
    assert_eq!(state.error_kind, Some(ProviderErrorKind::RateLimited));
    assert_eq!(
        state
            .snapshot
            .unwrap()
            .usage_histories
            .local_device
            .unwrap()
            .today
            .unwrap()
            .estimated_cost_usd,
        Some(1.0)
    );
}

#[test]
fn ollama_stays_unpriced_in_opencode_others_and_kimi_short_aliases_route_to_kimi() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, false);
    insert_message(
        &connection,
        "session-1",
        "m-ollama",
        timestamp(),
        r#"{
            "role":"assistant",
            "providerID":"ollama",
            "modelID":"glm-4.7-flash",
            "tokens":{"input":1000,"output":500,"reasoning":0,"cache":{"read":0,"write":0}}
        }"#,
    );
    insert_message(
        &connection,
        "session-1",
        "m-kimi",
        timestamp(),
        r#"{
            "role":"assistant",
            "providerID":"moonshot-cn",
            "modelID":"k2p5",
            "tokens":{"input":1000,"output":500,"reasoning":0,"cache":{"read":0,"write":0}}
        }"#,
    );
    drop(connection);

    let pricing = crate::pricing::test_bundled_pricing();
    let scanner = OpenCodeUsageScanner::for_paths(vec![path.clone()]);
    let opencode = scanner
        .scan_paths(vec![path.clone()], now(), &pricing)
        .unwrap()
        .unwrap();
    assert!(opencode.usage.today.is_none());
    let other_today = opencode.usage.other_usage.unwrap().today.unwrap();
    assert_eq!(other_today.tokens, 1500);
    assert_eq!(other_today.estimated_cost_usd, None);

    let mut zai_acc = DailyUsageAccumulator::default();
    assert!(!scanner
        .scan_into(now(), &pricing, "zai", &mut zai_acc)
        .unwrap());
    assert!(zai_acc.build(now(), "test").today.is_none());

    let mut kimi_acc = DailyUsageAccumulator::default();
    assert!(scanner
        .scan_into(now(), &pricing, "kimi", &mut kimi_acc)
        .unwrap());
    assert_eq!(kimi_acc.build(now(), "test").today.unwrap().tokens, 1500);
}

#[test]
fn partially_priced_others_steps_keep_their_unpriced_tokens() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, true);
    insert_message(
        &connection,
        "session",
        "other-partial",
        timestamp(),
        r#"{"role":"assistant","providerID":"openai","modelID":"deepseek-v4-flash","cost":null}"#,
    );
    for (part, cost, input) in [
        ("part-priced", serde_json::json!(0.5), 100_u64),
        ("part-unpriced", serde_json::Value::Null, 300),
    ] {
        connection
            .execute(
                "INSERT INTO part (id, message_id, session_id, time_created, data)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    part,
                    "other-partial",
                    "session",
                    timestamp(),
                    serde_json::json!({
                        "type": "step-finish",
                        "cost": cost,
                        "tokens": {
                            "input": input,
                            "output": 0,
                            "reasoning": 0,
                            "cache": {"read": 0, "write": 0}
                        }
                    })
                    .to_string()
                ],
            )
            .unwrap();
    }
    drop(connection);

    let other = scan(vec![path]).usage.other_usage.unwrap().today.unwrap();
    assert_eq!(other.tokens, 400);
    assert_eq!(other.priced_tokens, 100);
    assert_eq!(other.estimated_cost_usd, Some(0.5));
    assert!(!other.estimate_complete);
}

fn service_refresh(
    provider: OpenCodeProvider,
    directory: &Path,
) -> crate::models::ProviderViewState {
    let service = service_for(provider, directory);
    tauri::async_runtime::block_on(service.refresh("opencode", true))
}

fn service_for(
    provider: OpenCodeProvider,
    directory: &Path,
) -> Arc<crate::service::ProviderService> {
    let storage =
        Arc::new(crate::storage::Storage::open(&directory.join("openquota-state.db")).unwrap());
    Arc::new(crate::service::ProviderService::new(
        Arc::new(crate::providers::ProviderRegistry::single_for_test(
            Arc::new(provider),
        )),
        storage,
    ))
}

#[test]
fn missing_go_key_does_not_freshen_unreadable_or_absent_local_history() {
    let directory = tempdir().unwrap();
    let make = || {
        OpenCodeProvider::with_dependencies(
            OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
            test_client("http://127.0.0.1:1"),
            pricing_store(directory.path()),
            now(),
        )
    };
    let missing = service_refresh(make(), directory.path());
    assert_eq!(missing.error_kind, Some(ProviderErrorKind::Authentication));
    assert_eq!(
        missing.error.as_deref(),
        Some("OpenCode was not detected. Sign in to OpenCode Go or use OpenCode locally first.")
    );
    assert!(missing
        .snapshot
        .unwrap()
        .usage_histories
        .local_device_status
        .unwrap()
        .error
        .is_none());
    assert!(!missing.stale);
    let mut local =
        crate::models::UsageHistories::local_device(crate::models::UsageHistory::default());
    let old = chrono::Utc::now() - chrono::Duration::hours(2);
    local.local_device_status = Some(crate::models::LocalUsageStatus {
        refreshed_at: Some(old),
        error: None,
        warnings: vec![],
    });
    crate::storage::Storage::open(&directory.path().join("openquota-state.db"))
        .unwrap()
        .save_local_usage("opencode", &local)
        .unwrap();
    fs::write(directory.path().join("opencode.db"), b"corrupt").unwrap();
    let failed = service_refresh(make(), directory.path());
    assert_eq!(failed.error_kind, Some(ProviderErrorKind::LocalData));
    assert!(failed.stale);
    let snapshot = failed.snapshot.unwrap();
    assert_eq!(snapshot.refreshed_at, chrono::DateTime::UNIX_EPOCH);
    assert_eq!(
        snapshot
            .usage_histories
            .local_device_status
            .unwrap()
            .refreshed_at,
        Some(old)
    );
}

#[test]
fn readable_local_database_needs_no_go_login() {
    let directory = tempdir().unwrap();
    let connection = create_database(&directory.path().join("opencode.db"), false);
    insert_message(
        &connection,
        "session",
        "message",
        timestamp(),
        &exact_message("opencode", "priced-model", 1.0, 100, 0),
    );
    drop(connection);
    let provider = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        test_client("http://127.0.0.1:1"),
        pricing_store(directory.path()),
        now(),
    );
    let state = service_refresh(provider, directory.path());
    assert!(state.error.is_none());
    let snapshot = state.snapshot.unwrap();
    assert_eq!(snapshot.refreshed_at, chrono::DateTime::UNIX_EPOCH);
    assert!(snapshot.quotas.is_empty());
    assert!(snapshot
        .usage_histories
        .local_device_status
        .unwrap()
        .error
        .is_none());
    assert_eq!(
        snapshot
            .usage_histories
            .local_device
            .unwrap()
            .today
            .unwrap()
            .estimated_cost_usd,
        Some(1.0)
    );
}

fn usage_export() -> String {
    [
        "day,user_type,user_id,user_name,provider,model,requests,input_tokens,output_tokens,cache_read_tokens,cache_write_5m_tokens,cache_write_1h_tokens,cost_micro_cents,cost_usd",
        "2026-07-18,member,user_1,ada@example.com,opencode-go,glm-5.3-flash,2,11901,27,0,0,0,179865,0.00179865",
        "2026-07-18,member,user_1,ada@example.com,anthropic,claude-sonnet-5-5,9,1000,10,0,0,0,0,0.00",
        "2026-07-10,service_account,svcacct_1,CI,opencode-go,glm-5.3,114,790290,264650,4579405,0,0,346151130,3.4615113",
    ]
    .map(|line| format!("{line}\r\n"))
    .concat()
}

fn go_key_provider(directory: &Path, export_status: u16, export_body: &str) -> OpenCodeProvider {
    fs::write(
        directory.join("auth.json"),
        r#"{"opencode-go":{"type":"api","key":"secret-key"}}"#,
    )
    .unwrap();
    let usage = serde_json::json!({"usage": {
        "rolling": {"percent": 31, "resetsAt": "2026-07-18T14:00:00Z", "status": "ok"},
        "weekly": {"percent": 40, "resetsAt": "2026-07-20T00:00:00Z", "status": "ok"},
        "monthly": {"percent": 50, "resetsAt": "2026-08-01T00:00:00Z", "status": "ok"}
    }})
    .to_string();
    OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.to_path_buf()),
        OpenCodeClient::for_test_export(
            &crate::providers::test_http::serve_once(200, &[], &usage),
            &crate::providers::test_http::serve_once(export_status, &[], export_body),
            Duration::from_secs(1),
        ),
        pricing_store(directory),
        now(),
    )
}

#[test]
fn failed_account_history_keeps_the_previous_one_and_the_quotas() {
    let directory = tempdir().unwrap();
    let first = service_refresh(
        go_key_provider(directory.path(), 200, &usage_export()),
        directory.path(),
    );
    let first_account = first.snapshot.unwrap().usage_histories.account.unwrap();

    let second = service_refresh(
        go_key_provider(directory.path(), 500, "{}"),
        directory.path(),
    );

    assert!(second.error.is_none());
    let snapshot = second.snapshot.unwrap();
    assert_eq!(snapshot.quotas[0].used_percent, 31.0);
    assert_eq!(snapshot.usage_histories.account, Some(first_account));
    assert_eq!(
        snapshot.warnings,
        ["OpenCode account usage history could not be refreshed."]
    );
}

#[test]
fn unreadable_export_bodies_count_as_failed_history() {
    let directory = tempdir().unwrap();
    let refresh = go_key_provider(directory.path(), 200, "<html>sign in</html>")
        .refresh_for_service()
        .unwrap();

    let snapshot = refresh.snapshot;
    assert!(refresh.keep_previous_history);
    assert!(snapshot.usage_histories.account.is_none());
}

#[test]
fn members_without_usage_access_get_quotas_without_account_history() {
    let directory = tempdir().unwrap();
    let refresh = go_key_provider(directory.path(), 403, r#"{"error":"forbidden"}"#)
        .refresh_for_service()
        .unwrap();

    let snapshot = refresh.snapshot;
    assert!(!refresh.keep_previous_history);
    assert!(snapshot.warnings.is_empty());
    assert!(snapshot.usage_histories.account.is_none());
    assert_eq!(snapshot.quotas.len(), 3);
}

#[test]
fn v2_reads_hosted_totals_and_deduplicates_migrated_messages() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("opencode.db");
    let connection = create_database(&path, false);
    insert_message(
        &connection,
        "s",
        "old",
        timestamp(),
        &exact_message("opencode-go", "model", 1.0, 80, 20),
    );
    connection.execute_batch("CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, time_created INTEGER, data TEXT)").unwrap();
    let data = serde_json::json!({"model":{"id":"model","providerID":"opencode-go"},
        "tokens":{"input":80,"output":20,"reasoning":0,"cache":{"read":0,"write":0}},"cost":1});
    for (id, kind, provider, ts) in [
        ("old", "assistant", "opencode-go", timestamp()),
        ("new", "assistant", "opencode-go", timestamp()),
        ("user", "user", "opencode-go", timestamp()),
        ("local", "assistant", "other", timestamp()),
        ("expired", "assistant", "opencode-go", 1),
    ] {
        let mut data = data.clone();
        data["model"]["providerID"] = serde_json::json!(provider);
        connection
            .execute(
                "INSERT INTO session_message VALUES (?1,'s',?2,?3,?4)",
                params![id, kind, ts, data.to_string()],
            )
            .unwrap();
    }
    assert!(has_hosted_usage(&path).unwrap());
    let day = scan(vec![path.clone()]).usage.today.unwrap();
    assert_eq!(day.tokens, 200);
    assert_eq!(day.estimated_cost_usd, Some(2.0));
    connection.execute("DROP TABLE message", []).unwrap();
    assert_eq!(scan(vec![path]).usage.today.unwrap().tokens, 200);
}

#[test]
fn configured_go_key_takes_priority_over_opencode_login() {
    let directory = tempdir().unwrap();
    fs::write(
        directory.path().join("auth.json"),
        r#"{"opencode-go":{"type":"api","key":"login-key"}}"#,
    )
    .unwrap();
    let mut provider = OpenCodeProvider::with_dependencies(
        OpenCodePaths::for_data_directory(directory.path().to_path_buf()),
        test_client("http://127.0.0.1:1"),
        pricing_store(directory.path()),
        now(),
    );
    assert_eq!(
        provider.go_key().unwrap().as_deref().map(String::as_str),
        Some("login-key")
    );
    provider.configured_go_key = Some(zeroize::Zeroizing::new("  workspace-key ".to_owned()));
    assert_eq!(
        provider.go_key().unwrap().as_deref().map(String::as_str),
        Some("workspace-key")
    );
    provider.configured_go_key = Some(zeroize::Zeroizing::new(" ".to_owned()));
    assert_eq!(
        provider.go_key().unwrap().as_deref().map(String::as_str),
        Some("login-key")
    );
}

#[test]
fn database_override_replaces_the_data_directory_scan() {
    let directory = tempdir().unwrap();
    fs::write(directory.path().join("opencode.db"), "").unwrap();
    fs::write(directory.path().join("opencode-dev.db"), "").unwrap();
    let paths = OpenCodePaths::for_data_directory(directory.path().to_path_buf());
    assert_eq!(paths.database_files().unwrap().len(), 2);
    assert_eq!(
        paths
            .clone()
            .with_database_override("custom/state.db")
            .database_files()
            .unwrap(),
        [directory.path().join("custom/state.db")]
    );
    assert!(paths
        .with_database_override(":memory:")
        .database_files()
        .unwrap()
        .is_empty());
}

fn v2_database_with_message(provider: &str) -> tempfile::TempDir {
    let dir = tempdir().unwrap();
    let db = Connection::open(dir.path().join("opencode.db")).unwrap();
    db.execute_batch("CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT, type TEXT, time_created INTEGER, data TEXT)").unwrap();
    let model = if provider == "anthropic" {
        "claude-sonnet-4-6"
    } else {
        "priced-model"
    };
    let data = serde_json::json!({"model":{"id":model,"providerID":provider},
        "tokens":{"input":80,"output":20,"cache":{"read":0,"write":0}},"cost":1});
    db.execute(
        "INSERT INTO session_message VALUES ('m','s','assistant',?1,?2)",
        params![now().timestamp_millis(), data.to_string()],
    )
    .unwrap();
    dir
}

#[test]
fn hosted_usage_stays_on_opencode() {
    let dir = v2_database_with_message("opencode-go");
    let scanner =
        OpenCodeUsageScanner::new(OpenCodePaths::for_data_directory(dir.path().to_owned()));
    let results: Vec<_> = ["opencode", "claude", "codex"]
        .into_iter()
        .map(|card| {
            let mut accu = DailyUsageAccumulator::default();
            scanner
                .scan_into(now(), &pricing(), card, &mut accu)
                .unwrap();
            accu.build(now(), "test")
                .today
                .map(|period| (period.tokens, period.estimated_cost_usd))
        })
        .collect();
    assert_eq!(results, [Some((100, Some(1.0))), None, None]);
}

#[test]
fn direct_anthropic_usage_reaches_claude() {
    let dir = v2_database_with_message("anthropic");
    let scanner =
        OpenCodeUsageScanner::new(OpenCodePaths::for_data_directory(dir.path().to_owned()));
    let mut accu = DailyUsageAccumulator::default();
    scanner
        .scan_into(now(), &pricing(), "claude", &mut accu)
        .unwrap();
    assert_eq!(accu.build(now(), "test").today.map(|p| p.tokens), Some(100));
}

#[test]
fn preserve_v2_model() {
    let dir = v2_database_with_message("opencode-go");
    let super::database::DatabaseRead::Usable(data) =
        super::database::read_database(&dir.path().join("opencode.db"), 0, &pricing(), "opencode")
            .unwrap()
    else {
        panic!()
    };
    assert_eq!(data.records[0].model, "priced-model");
}

#[test]
fn failed_export_after_workspace_change() {
    let dir = tempdir().unwrap();
    let mut one = go_key_provider(dir.path(), 200, &usage_export());
    one.configured_go_key = Some(zeroize::Zeroizing::new("workspace-A".into()));
    let first = service_refresh(one, dir.path())
        .snapshot
        .unwrap()
        .usage_histories
        .account
        .unwrap();
    let mut two = go_key_provider(dir.path(), 500, "{}");
    two.configured_go_key = Some(zeroize::Zeroizing::new("workspace-B".into()));
    let service = service_for(two, dir.path());
    let startup = service.state().providers["opencode"]
        .snapshot
        .clone()
        .unwrap();
    assert!(startup.usage_histories.account.is_none());
    assert!(startup.usage_histories.local_device.is_some());
    let next = tauri::async_runtime::block_on(service.refresh("opencode", true))
        .snapshot
        .unwrap();
    assert_eq!(next.quotas.len(), 3);
    assert!(first.today.is_some());
    assert!(
        next.usage_histories.account.is_none(),
        "workspace B received history from A"
    );
}

#[test]
fn failed_quota_after_cli_login_switch_keeps_only_device_usage() {
    let dir = tempdir().unwrap();
    let provider = go_key_provider(dir.path(), 200, &usage_export());
    let service = service_for(provider, dir.path());
    let refresh = || tauri::async_runtime::block_on(service.refresh("opencode", true));
    assert!(refresh()
        .snapshot
        .unwrap()
        .usage_histories
        .account
        .is_some());

    // The one-shot quota server has closed. A new login must not inherit the old view.
    fs::write(
        dir.path().join("auth.json"),
        r#"{"opencode-go":{"type":"api","key":"another-key"}}"#,
    )
    .unwrap();
    let failed = refresh();
    assert_eq!(failed.error_kind, Some(ProviderErrorKind::Network));
    let snapshot = failed.snapshot.unwrap();
    assert!(snapshot.usage_histories.local_device.is_some());
    assert!(snapshot.usage_histories.account.is_none());
    assert!(snapshot.quotas.is_empty());
}

#[test]
fn preserve_utc_date() {
    let history =
        super::account_history::account_history(&usage_export(), now(), &pricing()).unwrap();
    assert_eq!(history.daily[0].date, "2026-07-18");
    let next_day = Utc.with_ymd_and_hms(2026, 7, 19, 0, 1, 0).unwrap();
    let after_midnight =
        super::account_history::account_history(&usage_export(), next_day, &pricing()).unwrap();
    assert!(after_midnight.today.is_none());
    assert_eq!(after_midnight.yesterday, history.today);
}

#[test]
fn export_with_utf8_bom() {
    let dir = tempdir().unwrap();
    let provider = go_key_provider(dir.path(), 200, &format!("\u{feff}{}", usage_export()));
    let loaded = provider.refresh_for_service().unwrap().snapshot;
    assert_eq!(
        loaded
            .usage_histories
            .account
            .unwrap()
            .today
            .map(|p| p.tokens),
        Some(11928)
    );
}
