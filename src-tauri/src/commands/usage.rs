use std::sync::Arc;

use tauri::{AppHandle, Emitter, State};

use crate::{
    commands::settings::SettingsWatch,
    models::{ResetClaimOutcome, ResetCreditKind},
    notifications::finish_refresh,
    pacing::NotificationEvaluator,
    providers::{
        claude::reset_claim::ClaudeResetClaimService, cliproxyapi::CliProxyApiProviders,
        codex::reset_claim::CodexResetClaimService, sub2api::Sub2ApiProviders,
    },
    service::{ProviderService, UsageViewState},
    settings::SettingsService,
    tray_presentation,
};

pub(crate) fn publish_refresh_progress(
    app: &AppHandle,
    settings: &SettingsService,
    state: &UsageViewState,
) {
    let _ = app.emit("usage-state", state);
    tray_presentation::update(app, state, &settings.get(), settings.registry());
}

#[tauri::command]
pub async fn claim_codex_reset_credit(
    app: AppHandle,
    claims: State<'_, Arc<CodexResetClaimService>>,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
    expires_at: chrono::DateTime<chrono::Utc>,
    redeem_request_id: String,
) -> Result<ResetClaimOutcome, String> {
    if !settings
        .enabled_provider_ids()
        .iter()
        .any(|id| id == "codex")
    {
        return Err("Codex is not enabled.".to_owned());
    }
    let claims = claims.inner().clone();
    let outcome =
        tauri::async_runtime::spawn_blocking(move || claims.claim(expires_at, &redeem_request_id))
            .await
            .map_err(|_| "The reset claim could not be completed.".to_owned())?;

    if outcome != ResetClaimOutcome::Failed {
        let watch = SettingsWatch::new(&settings);
        service.refresh("codex", true).await;
        let state = service.state();
        watch.emit_if_changed(&app, &settings);
        let _ = app.emit("usage-state", &state);
        finish_refresh(&app, &state, &settings, &notifications);
    }
    Ok(outcome)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn claim_claude_reset_credit(
    app: AppHandle,
    claims: State<'_, Arc<ClaudeResetClaimService>>,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    kind: Option<ResetCreditKind>,
    claim_account: String,
    redeem_request_id: String,
) -> Result<ResetClaimOutcome, String> {
    if !settings
        .enabled_provider_ids()
        .iter()
        .any(|id| id == "claude")
    {
        return Err("Claude is not enabled.".to_owned());
    }
    let claims = claims.inner().clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        claims.claim(expires_at, kind, &claim_account, &redeem_request_id)
    })
    .await
    .map_err(|_| "The reset claim could not be completed.".to_owned())?;

    // An uncertain debit may have succeeded; refresh once without resending the claim.
    if outcome != ResetClaimOutcome::Failed {
        let watch = SettingsWatch::new(&settings);
        service.refresh("claude", true).await;
        let state = service.state();
        watch.emit_if_changed(&app, &settings);
        let _ = app.emit("usage-state", &state);
        finish_refresh(&app, &state, &settings, &notifications);
    }
    Ok(outcome)
}

/// Claims a reset credit of an upstream account on a Sub2API or CLIProxyAPI card, through the
/// connection that keeps the account.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn claim_upstream_reset_credit(
    app: AppHandle,
    sub2api: State<'_, Arc<Sub2ApiProviders>>,
    cliproxyapi: State<'_, Arc<CliProxyApiProviders>>,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
    provider_id: String,
    account_id: String,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    kind: Option<ResetCreditKind>,
    redeem_request_id: String,
) -> Result<ResetClaimOutcome, String> {
    if !settings.enabled_provider_ids().contains(&provider_id) {
        return Err("Provider is not enabled.".to_owned());
    }
    let redeem_request_id = redeem_request_id.trim().to_owned();
    if redeem_request_id.is_empty() || redeem_request_id.len() > 128 {
        return Ok(ResetClaimOutcome::Failed);
    }
    let claim: Box<dyn FnOnce() -> ResetClaimOutcome + Send> =
        if crate::providers::cliproxyapi::is_provider(&provider_id) {
            let providers = cliproxyapi.inner().clone();
            let provider_id = provider_id.clone();
            Box::new(move || {
                providers.claim_reset_credit(
                    &provider_id,
                    &account_id,
                    expires_at,
                    kind,
                    &redeem_request_id,
                )
            })
        } else if let Some(provider) = sub2api.provider(&provider_id) {
            Box::new(move || {
                provider.claim_reset_credit(&account_id, expires_at, kind, &redeem_request_id)
            })
        } else {
            return Err("This card has no reset credits to claim.".to_owned());
        };
    let outcome = tauri::async_runtime::spawn_blocking(claim)
        .await
        .map_err(|_| "The reset claim could not be completed.".to_owned())?;

    // An uncertain claim may have been applied; refresh once without resending it.
    if outcome != ResetClaimOutcome::Failed {
        let watch = SettingsWatch::new(&settings);
        service.refresh(&provider_id, true).await;
        let state = service.state();
        watch.emit_if_changed(&app, &settings);
        let _ = app.emit("usage-state", &state);
        finish_refresh(&app, &state, &settings, &notifications);
    }
    Ok(outcome)
}

#[tauri::command]
pub async fn refresh_usage(
    app: AppHandle,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
) -> Result<UsageViewState, ()> {
    let watch = SettingsWatch::new(&settings);
    let state = service
        .refresh_all_with_progress(&settings.enabled_provider_ids(), true, |state| {
            watch.emit_if_changed(&app, &settings);
            publish_refresh_progress(&app, &settings, state);
        })
        .await;
    watch.emit_if_changed(&app, &settings);
    let _ = app.emit("usage-state", &state);
    finish_refresh(&app, &state, &settings, &notifications);
    Ok(state)
}

#[tauri::command]
pub async fn refresh_provider_usage(
    app: AppHandle,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
    provider_id: String,
) -> Result<UsageViewState, String> {
    if !settings.enabled_provider_ids().contains(&provider_id) {
        return Err("Provider is not enabled.".to_owned());
    }

    let watch = SettingsWatch::new(&settings);
    service.refresh(&provider_id, true).await;
    let state = service.state();
    watch.emit_if_changed(&app, &settings);
    let _ = app.emit("usage-state", &state);
    finish_refresh(&app, &state, &settings, &notifications);
    Ok(state)
}
