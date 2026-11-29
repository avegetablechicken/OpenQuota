import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  ApiKeyMutationOutcome,
  AppSettings,
  BootstrapState,
  ProviderApiKeyState,
  ProxyExitLocation,
  ResetClaimOutcome,
  ResetCreditKind,
  SettingsViewState,
  CliProxyApiConfigInput,
  CliProxyApiConfigOutcome,
  CliProxyApiConfigState,
  Sub2ApiConfigInput,
  Sub2ApiConfigOutcome,
  Sub2ApiConfigState,
  UpdateProgress,
  UpdateStatus,
  UsageViewState,
} from './types';

type StopListening = () => void;
type PayloadHandler<T> = (payload: T) => void;
export type PanelResizeEdge = 'top' | 'bottom';
export type PanelHeightMode = 'automatic' | 'manual';

function onEvent<T>(name: string, handler: PayloadHandler<T>): Promise<StopListening> {
  return listen<T>(name, (event) => handler(event.payload));
}

export function reportFirstPanelFrame(bootstrapMs: number, documentMs: number) {
  return invoke<void>('report_first_panel_frame', { bootstrapMs, documentMs });
}

export function getBootstrapState() {
  return invoke<BootstrapState>('get_bootstrap_state');
}

export function refreshUsage() {
  return invoke<UsageViewState>('refresh_usage');
}

export function refreshProviderUsage(providerId: string) {
  return invoke<UsageViewState>('refresh_provider_usage', { providerId });
}

export function claimCodexResetCredit(expiresAt: string, redeemRequestId: string) {
  return invoke<ResetClaimOutcome>('claim_codex_reset_credit', { expiresAt, redeemRequestId });
}

export function claimClaudeResetCredit(
  expiresAt: string | null,
  kind: ResetCreditKind | null,
  claimAccount: string,
  redeemRequestId: string,
) {
  return invoke<ResetClaimOutcome>('claim_claude_reset_credit', {
    expiresAt,
    kind,
    claimAccount,
    redeemRequestId,
  });
}

export function claimUpstreamResetCredit(
  providerId: string,
  accountId: string,
  expiresAt: string | null,
  kind: ResetCreditKind | null,
  redeemRequestId: string,
) {
  return invoke<ResetClaimOutcome>('claim_upstream_reset_credit', {
    providerId,
    accountId,
    expiresAt,
    kind,
    redeemRequestId,
  });
}

export function openProviderLink(providerId: string, linkIndex: number) {
  return invoke<void>('open_provider_link', { providerId, linkIndex });
}

export function getProviderApiKeyState(providerId: string) {
  return invoke<ProviderApiKeyState | null>('get_provider_api_key_state', { providerId });
}

export function saveProviderApiKey(providerId: string, apiKey: string) {
  return invoke<ApiKeyMutationOutcome>('save_provider_api_key', { providerId, apiKey });
}

export function deleteProviderApiKey(providerId: string) {
  return invoke<ApiKeyMutationOutcome>('delete_provider_api_key', { providerId });
}

export function getSub2ApiConfigState(providerId: string) {
  return invoke<Sub2ApiConfigState>('get_sub2api_config_state', { providerId });
}

export function resolveSub2ApiCodexProvider(provider: string) {
  return invoke<string>('resolve_sub2api_codex_provider', { provider });
}

export function resolveSub2ApiClaudeProvider(provider: string) {
  return invoke<string>('resolve_sub2api_claude_provider', { provider });
}

export function saveSub2ApiConfig(providerId: string, config: Sub2ApiConfigInput) {
  return invoke<Sub2ApiConfigOutcome>('save_sub2api_config', { providerId, config });
}

export function clearSub2ApiConfig(providerId: string) {
  return invoke<Sub2ApiConfigOutcome>('clear_sub2api_config', { providerId });
}

export function deleteSub2ApiConfig(providerId: string) {
  return invoke<Sub2ApiConfigOutcome>('delete_sub2api_config', { providerId });
}

export function getCliProxyApiConfigState(providerId: string) {
  return invoke<CliProxyApiConfigState>('get_cliproxyapi_config_state', { providerId });
}

export function saveCliProxyApiConfig(providerId: string, config: CliProxyApiConfigInput) {
  return invoke<CliProxyApiConfigOutcome>('save_cliproxyapi_config', { providerId, config });
}

export function deleteCliProxyApiConfig(providerId: string) {
  return invoke<CliProxyApiConfigOutcome>('delete_cliproxyapi_config', { providerId });
}

export function getAppSettings() {
  return invoke<SettingsViewState>('get_app_settings');
}

export function saveAppSettings(
  settings: AppSettings,
  expectedSettingsRevision: number,
  expectedAccountRevision: number,
) {
  return invoke<SettingsViewState>('save_app_settings', {
    settings,
    expectedSettingsRevision,
    expectedAccountRevision,
  });
}

export function resetCustomization(
  expectedSettingsRevision: number,
  expectedAccountRevision: number,
) {
  return invoke<SettingsViewState>('reset_customization', {
    expectedSettingsRevision,
    expectedAccountRevision,
  });
}

export function resetAllSettings(
  expectedSettingsRevision: number,
  expectedAccountRevision: number,
) {
  return invoke<SettingsViewState>('reset_all_settings', {
    expectedSettingsRevision,
    expectedAccountRevision,
  });
}

export function resetProviderCustomization(
  providerId: string,
  expectedSettingsRevision: number,
  expectedAccountRevision: number,
) {
  return invoke<SettingsViewState>('reset_provider_customization', {
    providerId,
    expectedSettingsRevision,
    expectedAccountRevision,
  });
}

export function requestNotificationPermission() {
  return invoke<SettingsViewState>('request_notification_permission');
}

export function openNotificationSettings() {
  return invoke<void>('open_notification_settings');
}

export function getLogPath() {
  return invoke<string>('get_log_path');
}

export function openLogFolder() {
  return invoke<void>('open_log_folder');
}

export function dismissMainWindow() {
  return invoke<void>('dismiss_main_window');
}

export function getPanelResizeEdge() {
  return invoke<PanelResizeEdge>('get_panel_resize_edge');
}

export function getPanelHeightMode() {
  return invoke<PanelHeightMode>('get_panel_height_mode');
}

export function fitPanelToContent(height: number) {
  return invoke<boolean>('fit_panel_to_content', { height });
}

export function setPanelHeightAutomatic() {
  return invoke<void>('set_panel_height_automatic');
}

export function setPanelHeightManual() {
  return invoke<void>('set_panel_height_manual');
}

export function beginPanelResize() {
  return invoke<PanelResizeEdge>('begin_panel_resize');
}

export function lockPanelResizeAxis() {
  return invoke<void>('lock_panel_resize_axis');
}

/// Moves menu bar keyboard navigation to the neighbouring status item (macOS 27).
export function navigateMenuBar(right: boolean) {
  return invoke<void>('navigate_menu_bar', { right });
}

export type MenuBarSession = { active: boolean; keyboard: boolean };

/// The window opened as the status item's menu (macOS 27), or closed again.
export function onMenuBarSession(handler: PayloadHandler<MenuBarSession>) {
  return onEvent('menu-bar-session', handler);
}

export function quitApplication() {
  return invoke<void>('quit_app');
}

export function checkForApplicationUpdates() {
  return invoke<UpdateStatus>('check_for_updates');
}

export function installApplicationUpdate() {
  return invoke<void>('install_update');
}

export function openUpdatePage() {
  return invoke<void>('open_update_page');
}

export function onUsageState(handler: PayloadHandler<UsageViewState>) {
  return onEvent('usage-state', handler);
}

export function onSettingsState(handler: PayloadHandler<SettingsViewState>) {
  return onEvent('settings-state', handler);
}

export function onOpenScreen(handler: PayloadHandler<string>) {
  return onEvent('open-screen', handler);
}

export function onMainWindowHidden(handler: PayloadHandler<void>) {
  return onEvent('main-window-hidden', handler);
}

export function onMainWindowShown(handler: PayloadHandler<void>) {
  return onEvent('main-window-shown', handler);
}

export function onUpdateProgress(handler: PayloadHandler<UpdateProgress>) {
  return onEvent('update-progress', handler);
}

export function probeProviderProxy(providerId: string, proxy: string) {
  return invoke<ProxyExitLocation>('probe_provider_proxy', { providerId, proxy });
}

export interface PanelBackdrop {
  composited: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
  image: string | null;
}

export async function onPanelBackdrop(handler: PayloadHandler<PanelBackdrop>) {
  const stop = await onEvent('panel-backdrop', handler);
  try {
    await invoke('replay_panel_backdrop');
  } catch (error) {
    stop();
    throw error;
  }
  return stop;
}
