use std::sync::Arc;

use tauri::{AppHandle, Emitter, State};

use crate::{
    commands::settings::SettingsWatch,
    models::{ResetClaimOutcome, ResetCreditKind},
    notifications::finish_refresh,
    pacing::NotificationEvaluator,
    providers::{ProviderRegistry, ResetCreditClaim},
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

/// Claims a reset credit a card offered, through the provider that offered it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn claim_reset_credit(
    app: AppHandle,
    registry: State<'_, Arc<ProviderRegistry>>,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
    provider_id: String,
    account: Option<String>,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    kind: Option<ResetCreditKind>,
    redeem_request_id: String,
) -> Result<ResetClaimOutcome, String> {
    // A claim refused before anything is sent is Failed, not an error: the frontend reads a
    // rejected command as a lost answer and blocks the credit as Uncertain until it expires.
    let refused = |reason: &str| {
        crate::app_warn!("reset", "reset claim for {provider_id} not sent: {reason}");
        Ok(ResetClaimOutcome::Failed)
    };
    if !settings.enabled_provider_ids().contains(&provider_id) {
        return refused("provider is not enabled");
    }
    let Some(provider) = registry.runtime(&provider_id) else {
        return refused("provider is not available");
    };
    let claim = ResetCreditClaim {
        account,
        expires_at,
        kind,
        request_id: redeem_request_id,
    };
    // A claim stopped part way may have been applied.
    let claim_service = service.inner().clone();
    let claim_provider_id = provider_id.clone();
    let Some(outcome) = tauri::async_runtime::spawn_blocking(move || {
        let outcome = provider.claim_reset_credit(&claim)?;
        if let (ResetClaimOutcome::Success, Some(account), Some(metric)) = (
            outcome,
            claim.account.as_deref(),
            provider.reset_inventory_metric(),
        ) {
            claim_service.invalidate_reset_inventory(&claim_provider_id, account, metric);
        }
        Some(outcome)
    })
    .await
    .unwrap_or(Some(ResetClaimOutcome::Uncertain)) else {
        return refused("the card has no reset credits to claim");
    };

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
        .refresh_all_with_progress(
            &settings.enabled_provider_ids(),
            crate::service::RefreshReason::Manual,
            |state| {
                watch.emit_if_changed(&app, &settings);
                publish_refresh_progress(&app, &settings, state);
            },
        )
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
