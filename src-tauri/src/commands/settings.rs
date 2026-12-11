use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex},
};

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::GlobalShortcutExt;
use tauri_plugin_opener::OpenerExt;

use crate::{
    apply_shortcut_change, autostart_is_enabled, autostart_needs_approval, child_process,
    commands::usage::publish_refresh_progress,
    desktop_integration::DesktopIntegration,
    models::{
        AppSettings, MenuBarStyle, MetricPolicyView, ProviderLink, SettingsViewState,
        UpdateFrequency, UsageDisplay, WindowMode,
    },
    notifications::{finish_refresh, permission as notification_permission},
    pacing::NotificationEvaluator,
    providers::{detect_local_credentials, ProviderRegistry},
    service::ProviderService,
    set_autostart,
    settings::{CredentialDetectionPlan, SettingsService},
    tray_presentation,
    window::PanelResizeSession,
};

#[derive(Clone, Copy)]
enum SettingsSaveMode {
    Normal,
    ResetAll,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TraySetting {
    MenuBarStyle(MenuBarStyle),
    WindowMode(WindowMode),
    UsageDisplay(UsageDisplay),
    UpdateFrequency(UpdateFrequency),
    LaunchAtLoginToggle,
    #[cfg(any(target_os = "macos", test))]
    MenuBarMetricPinned {
        metric_id: String,
        pinned: bool,
    },
}

pub(crate) fn apply_tray_setting(app: &AppHandle, setting: TraySetting) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let service = app.state::<Arc<ProviderService>>().inner().clone();
        let settings_service = app.state::<Arc<SettingsService>>().inner().clone();
        let notifications = app.state::<Arc<NotificationEvaluator>>().inner().clone();

        for _ in 0..3 {
            let (current, settings_revision, account_revision) =
                settings_service.get_with_revisions();
            let mut next = current.clone();
            match &setting {
                TraySetting::MenuBarStyle(value) => next.menu_bar_style = *value,
                TraySetting::WindowMode(value) => next.window_mode = *value,
                TraySetting::UsageDisplay(value) => next.usage_display = *value,
                TraySetting::UpdateFrequency(value) => next.update_frequency = *value,
                TraySetting::LaunchAtLoginToggle => next.launch_at_login = !current.launch_at_login,
                #[cfg(any(target_os = "macos", test))]
                TraySetting::MenuBarMetricPinned { metric_id, pinned } => {
                    if let Some(provider) = next.providers.iter_mut().find(|provider| {
                        provider
                            .metrics
                            .iter()
                            .any(|metric| metric.id == *metric_id)
                    }) {
                        let can_add_star = crate::metric_policy::MetricPolicy::for_provider(
                            settings_service.registry(),
                            &provider.id,
                        )
                        .can_add_star(&provider.metrics);
                        // The menu disables extra stars, but a stale menu must not exceed the cap.
                        if !*pinned || can_add_star {
                            if let Some(metric) = provider
                                .metrics
                                .iter_mut()
                                .find(|metric| metric.id == *metric_id)
                            {
                                metric.pinned = *pinned;
                            }
                        }
                    }
                }
            }
            if next == current {
                // The clicked check item toggled itself natively; rebuild the
                // menu so a reselected or refused choice keeps its mark.
                crate::tray::update_tray_menu(&app, &current);
                return;
            }

            match save_app_settings_inner(
                app.clone(),
                service.clone(),
                settings_service.clone(),
                notifications.clone(),
                next,
                settings_revision,
                account_revision,
                SettingsSaveMode::Normal,
            )
            .await
            {
                Ok(_) => return,
                Err(error) if error.starts_with("Settings changed before") => continue,
                Err(error) => {
                    crate::app_warn!("config", "tray setting could not be saved: {error}");
                    crate::tray::update_tray_menu(&app, &settings_service.get());
                    return;
                }
            }
        }

        crate::app_warn!(
            "config",
            "tray setting could not be saved after concurrent changes"
        );
        crate::tray::update_tray_menu(&app, &settings_service.get());
    });
}

#[tauri::command(async)]
pub fn get_app_settings(
    app: AppHandle,
    settings: State<'_, Arc<SettingsService>>,
) -> SettingsViewState {
    settings_view_state(&app, &settings)
}

#[tauri::command]
pub async fn save_app_settings(
    app: AppHandle,
    service: State<'_, Arc<ProviderService>>,
    settings_service: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
    settings: AppSettings,
    expected_settings_revision: u64,
    expected_account_revision: u64,
) -> Result<SettingsViewState, String> {
    let (state, _, _) = save_app_settings_inner(
        app,
        service.inner().clone(),
        settings_service.inner().clone(),
        notifications.inner().clone(),
        settings,
        expected_settings_revision,
        expected_account_revision,
        SettingsSaveMode::Normal,
    )
    .await?;
    Ok(state)
}

#[allow(clippy::too_many_arguments)]
async fn save_app_settings_inner(
    app: AppHandle,
    service: Arc<ProviderService>,
    settings_service: Arc<SettingsService>,
    notifications: Arc<NotificationEvaluator>,
    settings: AppSettings,
    expected_settings_revision: u64,
    expected_account_revision: u64,
    mode: SettingsSaveMode,
) -> Result<(SettingsViewState, Vec<String>, CredentialDetectionPlan), String> {
    let command_guard = settings_service.lock_command_mutation().await;
    let previous = settings_service.get();
    let next_shortcut = settings.global_shortcut.clone();
    let autostart_changed = previous.launch_at_login != settings.launch_at_login;
    let window_mode_changed = previous.window_mode != settings.window_mode;
    apply_shortcut_change(
        &app,
        previous.global_shortcut.as_deref(),
        settings.global_shortcut.as_deref(),
    )?;
    if autostart_changed {
        if let Err(error) = set_autostart(&app, settings.launch_at_login) {
            let _ = apply_shortcut_change(
                &app,
                settings.global_shortcut.as_deref(),
                previous.global_shortcut.as_deref(),
            );
            return Err(error);
        }
    }
    if window_mode_changed {
        let Some(window) = app.get_webview_window(crate::window::MAIN_WINDOW) else {
            if autostart_changed {
                let _ = set_autostart(&app, previous.launch_at_login);
            }
            let _ = apply_shortcut_change(
                &app,
                settings.global_shortcut.as_deref(),
                previous.global_shortcut.as_deref(),
            );
            return Err("OpenQuota window is unavailable.".to_owned());
        };
        if let Err(error) = crate::window::apply_window_mode(&window, settings.window_mode, true) {
            if autostart_changed {
                let _ = set_autostart(&app, previous.launch_at_login);
            }
            let _ = apply_shortcut_change(
                &app,
                settings.global_shortcut.as_deref(),
                previous.global_shortcut.as_deref(),
            );
            return Err(error);
        }
    }
    let persisted = match mode {
        SettingsSaveMode::Normal => settings_service.update_from_view(
            settings,
            expected_settings_revision,
            expected_account_revision,
        ),
        SettingsSaveMode::ResetAll => settings_service.reset_all_from_view(
            settings,
            expected_settings_revision,
            expected_account_revision,
        ),
    };
    let updated = match persisted {
        Ok(settings) => settings,
        Err(error) => {
            crate::app_error!("config", "settings could not be persisted");
            if autostart_changed {
                let _ = set_autostart(&app, previous.launch_at_login);
            }
            let _ = apply_shortcut_change(
                &app,
                next_shortcut.as_deref(),
                previous.global_shortcut.as_deref(),
            );
            if window_mode_changed {
                if let Some(window) = app.get_webview_window(crate::window::MAIN_WINDOW) {
                    let _ = crate::window::apply_window_mode(&window, previous.window_mode, false);
                }
            }
            return Err(error);
        }
    };
    if previous.log_level != updated.log_level {
        crate::logging::set_level(updated.log_level);
        crate::app_info!(
            "config",
            "log level changed to {}",
            updated.log_level.log_label()
        );
    }
    if previous.theme != updated.theme {
        if let Some(window) = app.get_webview_window(crate::window::MAIN_WINDOW) {
            if crate::window::apply_panel_surface(&window, updated.theme).is_err() {
                crate::app_warn!("window", "panel surface theme could not be applied");
            }
        }
    }
    crate::app_debug!("config", "application settings persisted");
    if previous.update_frequency != updated.update_frequency {
        service.refresh_frequency_changed();
    }
    let state = service.state();
    tray_presentation::update(&app, &state, &updated, settings_service.registry());
    if previous.strict_active_configuration != updated.strict_active_configuration {
        // A state names the cards strict mode hides only while the mode is on, so the
        // panel needs a fresh one whenever the mode turns on or off.
        let _ = app.emit("usage-state", &state);
    }
    crate::tray::update_tray_menu(&app, &updated);
    let _ = app.emit(
        "settings-state",
        settings_view_state(&app, &settings_service),
    );

    let newly_enabled = newly_enabled_provider_ids(&previous, &updated);
    let credential_detection_plan = settings_service.reset_detection_plan();
    drop(command_guard);
    if matches!(mode, SettingsSaveMode::Normal) && !newly_enabled.is_empty() {
        service
            .refresh_enabled_with_progress(
                &newly_enabled,
                crate::service::RefreshReason::ProviderEnabled,
                |state| {
                    publish_refresh_progress(&app, &settings_service, state);
                },
            )
            .await;
        let state = service.state();
        let _ = app.emit("usage-state", &state);
        finish_refresh(&app, &state, &settings_service, &notifications);
    }
    Ok((
        settings_view_state(&app, &settings_service),
        newly_enabled,
        credential_detection_plan,
    ))
}

#[tauri::command]
pub async fn reset_customization(
    app: AppHandle,
    registry: State<'_, Arc<ProviderRegistry>>,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
    expected_settings_revision: u64,
    expected_account_revision: u64,
) -> Result<SettingsViewState, String> {
    crate::app_info!("config", "reset all customization requested");
    let command_guard = settings.lock_command_mutation().await;
    let previous = settings.get();
    let mut next = previous.clone();
    let detected_before_reset = next
        .providers
        .iter()
        .filter(|provider| provider.detected)
        .map(|provider| provider.id.clone())
        .collect::<HashSet<_>>();
    next.providers = settings.default_settings(&detected_before_reset).providers;
    next.detection_notice_dismissed = false;
    let next = settings.reset_layouts_from_view(
        next,
        expected_settings_revision,
        expected_account_revision,
    )?;
    let newly_enabled = newly_enabled_provider_ids(&previous, &next);
    let credential_detection_plan = settings.reset_detection_plan();
    tray_presentation::update(&app, &service.state(), &next, settings.registry());
    let state = settings_view_state(&app, &settings);
    let _ = app.emit("settings-state", &state);
    drop(command_guard);
    spawn_provider_reseed(
        app,
        registry.inner().clone(),
        service.inner().clone(),
        settings.inner().clone(),
        notifications.inner().clone(),
        credential_detection_plan,
        newly_enabled,
    );
    Ok(state)
}

#[tauri::command]
pub async fn reset_all_settings(
    app: AppHandle,
    registry: State<'_, Arc<ProviderRegistry>>,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    notifications: State<'_, Arc<NotificationEvaluator>>,
    expected_settings_revision: u64,
    expected_account_revision: u64,
) -> Result<SettingsViewState, String> {
    crate::app_info!("config", "reset all settings requested");
    let panel = app.state::<Arc<PanelResizeSession>>().inner().clone();
    let panel_reset = panel.begin_automatic_reset()?;
    let defaults = settings.reset_defaults();

    let result = save_app_settings_inner(
        app.clone(),
        service.inner().clone(),
        settings.inner().clone(),
        notifications.inner().clone(),
        defaults,
        expected_settings_revision,
        expected_account_revision,
        SettingsSaveMode::ResetAll,
    )
    .await;
    let (state, newly_enabled, credential_detection_plan) = match result {
        Ok(result) => result,
        Err(error) => {
            if let Err(rollback_error) = panel.rollback_automatic_reset(panel_reset) {
                crate::app_error!(
                    "config",
                    "panel state could not be restored after reset failure"
                );
                return Err(format!("{error} {rollback_error}"));
            }
            return Err(error);
        }
    };

    spawn_provider_reseed(
        app,
        registry.inner().clone(),
        service.inner().clone(),
        settings.inner().clone(),
        notifications.inner().clone(),
        credential_detection_plan,
        newly_enabled,
    );
    Ok(state)
}

fn spawn_provider_reseed(
    app: AppHandle,
    registry: Arc<ProviderRegistry>,
    service: Arc<ProviderService>,
    settings: Arc<SettingsService>,
    notifications: Arc<NotificationEvaluator>,
    plan: CredentialDetectionPlan,
    mut refresh_provider_ids: Vec<String>,
) {
    tauri::async_runtime::spawn(async move {
        let detected = detect_local_credentials(registry, plan.provider_ids()).await;
        let command_guard = settings.lock_command_mutation().await;
        let outcome = match settings.apply_credential_detection(&plan, &detected) {
            Ok(outcome) => Some(outcome),
            Err(_) => {
                crate::app_warn!(
                    "config",
                    "provider detection after reset could not be saved"
                );
                None
            }
        };
        if let Some(outcome) = outcome {
            tray_presentation::update(
                &app,
                &service.state(),
                &outcome.settings,
                settings.registry(),
            );
            let _ = app.emit("settings-state", settings_view_state(&app, &settings));
            for provider_id in outcome.newly_enabled_provider_ids {
                if !refresh_provider_ids.contains(&provider_id) {
                    refresh_provider_ids.push(provider_id);
                }
            }
        }
        drop(command_guard);
        let enabled = settings
            .enabled_provider_ids()
            .into_iter()
            .collect::<HashSet<_>>();
        refresh_provider_ids.retain(|provider_id| enabled.contains(provider_id));
        if refresh_provider_ids.is_empty() {
            return;
        }
        let usage_state = service
            .refresh_enabled_with_progress(
                &refresh_provider_ids,
                crate::service::RefreshReason::ProviderEnabled,
                |state| {
                    publish_refresh_progress(&app, &settings, state);
                },
            )
            .await;
        let _ = app.emit("usage-state", &usage_state);
        finish_refresh(&app, &usage_state, &settings, &notifications);
        let _ = app.emit("settings-state", settings_view_state(&app, &settings));
    });
}

fn newly_enabled_provider_ids(previous: &AppSettings, next: &AppSettings) -> Vec<String> {
    next.providers
        .iter()
        .filter(|provider| {
            provider.enabled
                && !previous
                    .providers
                    .iter()
                    .any(|old| old.id == provider.id && old.enabled)
        })
        .map(|provider| provider.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::newly_enabled_provider_ids;
    use crate::models::{AppSettings, ProviderLayout};

    fn provider(id: &str, enabled: bool) -> ProviderLayout {
        ProviderLayout {
            id: id.to_owned(),
            enabled,
            detected: true,
            expanded: false,
            metrics: Vec::new(),
        }
    }

    #[test]
    fn newly_enabled_providers_exclude_unchanged_and_disabled_entries() {
        let previous = AppSettings {
            providers: vec![provider("codex", true), provider("cursor", false)],
            ..AppSettings::default()
        };
        let next = AppSettings {
            providers: vec![
                provider("codex", true),
                provider("cursor", true),
                provider("claude", true),
                provider("disabled", false),
            ],
            ..AppSettings::default()
        };

        assert_eq!(
            newly_enabled_provider_ids(&previous, &next),
            vec!["cursor".to_owned(), "claude".to_owned()]
        );
    }
}

#[tauri::command]
pub async fn reset_provider_customization(
    app: AppHandle,
    service: State<'_, Arc<ProviderService>>,
    settings: State<'_, Arc<SettingsService>>,
    provider_id: String,
    expected_settings_revision: u64,
    expected_account_revision: u64,
) -> Result<SettingsViewState, String> {
    crate::app_info!("config", "provider customization reset for {provider_id}");
    let command_guard = settings.lock_command_mutation().await;
    let updated = settings.reset_provider(
        &provider_id,
        expected_settings_revision,
        expected_account_revision,
    )?;
    tray_presentation::update(&app, &service.state(), &updated, settings.registry());
    let state = settings_view_state(&app, &settings);
    let _ = app.emit("settings-state", &state);
    drop(command_guard);
    Ok(state)
}

#[tauri::command]
pub async fn request_notification_permission(
    app: AppHandle,
    settings: State<'_, Arc<SettingsService>>,
) -> Result<SettingsViewState, String> {
    crate::app_info!("notifications", "notification permission requested");
    let error = crate::notifications::request_permission(&app).await.err();
    if error.is_some() {
        crate::app_error!("notifications", "notification permission request failed");
    }
    Ok(settings.view_state(
        notification_permission(&app),
        error,
        app.state::<DesktopIntegration>().tray_available(),
        app.state::<DesktopIntegration>().platform_summary(),
    ))
}

#[tauri::command]
pub fn open_notification_settings() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let result = child_process::background_command("explorer.exe")
        .arg("ms-settings:notifications")
        .spawn();
    #[cfg(target_os = "macos")]
    let result = child_process::background_command("open")
        .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
        .spawn();
    #[cfg(target_os = "linux")]
    let result = [
        ("gnome-control-center", "notifications"),
        ("systemsettings", "kcm_notifications"),
        ("systemsettings5", "kcm_notifications"),
    ]
    .into_iter()
    .find_map(|(program, argument)| {
        child_process::background_command(program)
            .arg(argument)
            .spawn()
            .ok()
    })
    .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "settings unavailable"));

    result
        .map(|_| ())
        .map_err(|_| "Notification settings could not be opened on this system.".to_owned())
}

#[tauri::command]
pub fn get_log_path() -> String {
    crate::logging::log_path().to_string_lossy().into_owned()
}

#[tauri::command]
pub fn open_log_folder(app: AppHandle) -> Result<(), String> {
    let path = crate::logging::log_path();
    let result = if path.is_file() {
        app.opener().reveal_item_in_dir(&path)
    } else if let Some(parent) = path.parent() {
        app.opener()
            .open_path(parent.to_string_lossy(), None::<&str>)
    } else {
        return Err("The OpenQuota log folder is unavailable.".to_owned());
    };
    result
        .inspect(|_| crate::app_debug!("config", "log folder opened"))
        .map_err(|_| {
            crate::app_warn!("config", "log folder could not be opened");
            "The OpenQuota log folder could not be opened.".to_owned()
        })
}

pub(crate) fn settings_view_state(app: &AppHandle, service: &SettingsService) -> SettingsViewState {
    let (autostart, mut integration_error) = match autostart_is_enabled(app) {
        Ok(enabled) => (Some(enabled), None),
        Err(_) => (
            None,
            Some("Launch at login status could not be read.".to_owned()),
        ),
    };
    if autostart == Some(true) && autostart_needs_approval() {
        integration_error = Some(
            "macOS blocks OpenQuota from opening at login. Allow it in System Settings > General > Login Items."
                .to_owned(),
        );
    }
    if let Some(shortcut) = service.get().global_shortcut {
        if !app.global_shortcut().is_registered(shortcut.as_str()) {
            integration_error =
                Some("The saved global shortcut is currently unavailable.".to_owned());
        }
    }
    let mut state = service.view_state(
        notification_permission(app),
        integration_error,
        app.state::<DesktopIntegration>().tray_available(),
        app.state::<DesktopIntegration>().platform_summary(),
    );
    if let Some(enabled) = autostart {
        state.settings.launch_at_login = enabled;
    }
    state
}

/// The settings a refresh or a credential read can change behind the frontend's back: the
/// account revision, each Card's metric policy, and dynamic provider links, which change when a
/// Sub2API connection's Track or route is first read.
type ObservedSettings = (
    u64,
    BTreeMap<String, MetricPolicyView>,
    BTreeMap<String, Vec<ProviderLink>>,
);

pub(crate) struct SettingsWatch {
    seen: Mutex<ObservedSettings>,
}

static SETTINGS_WATCH_EMIT_LOCK: Mutex<()> = Mutex::new(());

impl SettingsWatch {
    pub(crate) fn new(service: &SettingsService) -> Self {
        Self {
            seen: Mutex::new(Self::observe(service)),
        }
    }

    fn observe(service: &SettingsService) -> ObservedSettings {
        (
            service.account_revision(),
            crate::metric_policy::views(service.registry()),
            service.registry().dynamic_provider_links(),
        )
    }

    /// Sends the settings state when either has changed since the last look.
    pub(crate) fn emit_if_changed(&self, app: &AppHandle, service: &SettingsService) {
        let now = Self::observe(service);
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *seen != now {
            *seen = now;
            drop(seen);
            // Serialize building and emitting so concurrent track discoveries cannot deliver
            // an older policy snapshot after a newer one at the same settings revision.
            let _emit_guard = SETTINGS_WATCH_EMIT_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = app.emit("settings-state", settings_view_state(app, service));
        }
    }
}
