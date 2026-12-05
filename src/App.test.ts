import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App.svelte';
import { chooseMenuItem, menuLabels, openMenu } from './test/nativeMenu';
import { selectOption } from './test/selectOption';
import * as shareCard from './lib/shareCard';
import { ProviderCatalogIndex } from './lib/metrics';
import type { PanelHeightMode } from './lib/backend';
import type {
  AppSettings,
  ProviderCatalog,
  ProviderViewState,
  SettingsViewState,
  UsageViewState,
} from './lib/types';
import {
  antigravityState,
  claudeState,
  codexState,
  liveState,
  providerCatalog,
  settingsState,
} from './test/appFixtures';

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
  currentMonitor: vi.fn(),
  startDragging: vi.fn(),
  startResizeDragging: vi.fn(),
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: mocks.listen }));
vi.mock('@tauri-apps/api/window', () => ({
  currentMonitor: mocks.currentMonitor,
  getCurrentWindow: () => ({
    scaleFactor: () => Promise.resolve(1),
    innerSize: () => Promise.resolve({ width: 320, height: 600 }),
    startDragging: mocks.startDragging,
    startResizeDragging: mocks.startResizeDragging,
  }),
}));

type InvokeArgs = {
  settings?: SettingsViewState['settings'];
  providerId?: string;
  linkIndex?: number;
  height?: number;
};
type InvokeImplementation = (command: string, args?: InvokeArgs) => unknown;

function mockInvoke(
  implementation: InvokeImplementation,
  catalog: ProviderCatalog = providerCatalog,
) {
  mocks.invoke.mockImplementation((command: string, args?: InvokeArgs) => {
    if (command === 'replay_panel_backdrop') return Promise.resolve();
    if (command === 'get_bootstrap_state') {
      return Promise.all([
        implementation('get_usage_state', args),
        implementation('get_app_settings', args),
      ]).then(([usage, settings]) => ({ usage, settings, catalog }));
    }
    return implementation(command, args);
  });
}

// Options opens from a right click on the dashboard where nothing has a menu of its own.
async function openOptions() {
  const page = document.querySelector('.content')!;
  await fireEvent.mouseDown(page, { button: 2 });
  await fireEvent.contextMenu(page, { clientX: 120, clientY: 160 });
}

// The usage scope is a pull-down in the Total Spend header.
async function chooseUsageScope(scope: string) {
  await fireEvent.click(screen.getByRole('button', { name: 'Usage Scope' }));
  await chooseMenuItem(scope);
}

describe('OpenQuota dashboard', () => {
  beforeEach(() => {
    mocks.currentMonitor.mockResolvedValue({
      scaleFactor: 1,
      workArea: { size: { width: 1280, height: 700 } },
    });
    mocks.listen.mockReset().mockResolvedValue(vi.fn());
    mocks.startDragging.mockReset().mockResolvedValue(undefined);
    mocks.startResizeDragging.mockReset().mockResolvedValue(undefined);
    mocks.invoke.mockReset();
    mockInvoke((command: string, args?: InvokeArgs) => {
      if (
        command === 'get_usage_state' ||
        command === 'refresh_usage' ||
        command === 'refresh_provider_usage'
      )
        return Promise.resolve(liveState);
      if (command === 'get_app_settings') return Promise.resolve(settingsState);
      if (command === 'save_app_settings')
        return Promise.resolve({
          ...settingsState,
          settings: args?.settings ?? settingsState.settings,
        });
      if (command === 'request_notification_permission')
        return Promise.resolve({ ...settingsState, notificationPermission: 'granted' });
      if (command === 'open_notification_settings') return Promise.resolve();
      if (command === 'open_provider_link') return Promise.resolve();
      if (command === 'reset_customization') return Promise.resolve(settingsState);
      if (command === 'reset_all_settings')
        return Promise.resolve({ ...settingsState, settingsRevision: 1 });
      if (command === 'reset_provider_customization') return Promise.resolve(settingsState);
      if (command === 'get_panel_resize_edge') return Promise.resolve('bottom');
      if (command === 'get_panel_height_mode') return Promise.resolve('automatic');
      if (command === 'fit_panel_to_content') return Promise.resolve(true);
      if (command === 'set_panel_height_automatic') return Promise.resolve();
      if (command === 'set_panel_height_manual') return Promise.resolve();
      if (command === 'begin_panel_resize') return Promise.resolve('bottom');
      if (command === 'lock_panel_resize_axis') return Promise.resolve();
      if (command === 'get_log_path') return Promise.resolve('C:\\OpenQuota\\logs\\OpenQuota.log');
      if (command === 'open_log_folder') return Promise.resolve();
      if (command === 'dismiss_main_window') return Promise.resolve();
      if (command === 'check_for_updates')
        return Promise.resolve({
          available: false,
          currentVersion: '0.1.0',
          version: null,
          body: null,
          installable: true,
          releaseUrl: 'https://github.com/deviffyy/OpenQuota/releases/latest',
        });
      return Promise.reject(new Error(`unexpected command ${command}`));
    });
  });
  afterEach(cleanup);

  it('restores the dashboard height when the tray reopens a shorter page during refresh', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', { configurable: true, value: {} });
    const rect = vi
      .spyOn(HTMLElement.prototype, 'getBoundingClientRect')
      .mockImplementation(function (this: HTMLElement) {
        return new DOMRect(0, 0, 320, this.dataset.screen === 'dashboard' ? 600 : 100);
      });
    const emit = (name: string, payload?: unknown) => {
      const registration = mocks.listen.mock.calls.find(([event]) => event === name);
      expect(registration, name).toBeDefined();
      registration![1]({ payload });
    };
    try {
      render(App);
      await waitFor(() =>
        expect(mocks.invoke).toHaveBeenCalledWith('fit_panel_to_content', { height: 595 }),
      );
      emit('settings-state', {
        ...settingsState,
        settingsRevision: settingsState.settingsRevision + 1,
        settings: { ...settingsState.settings, reduceAnimations: true },
      });
      await fireEvent.keyDown(document, { key: 'Enter' });
      await waitFor(() =>
        expect(mocks.invoke).toHaveBeenCalledWith('fit_panel_to_content', { height: 240 }),
      );
      emit('usage-state', { providers: { codex: { ...codexState, refreshing: true } } });
      emit('main-window-hidden');
      await waitFor(() =>
        expect(document.querySelector('.screen-page[data-screen="dashboard"]')).toBeInTheDocument(),
      );
      mocks.invoke.mockClear();
      emit('main-window-shown');
      await waitFor(() =>
        expect(mocks.invoke).toHaveBeenCalledWith('fit_panel_to_content', { height: 595 }),
      );
      expect(mocks.invoke.mock.calls.filter(([name]) => name === 'fit_panel_to_content')).toEqual([
        ['fit_panel_to_content', { height: 595 }],
      ]);
    } finally {
      rect.mockRestore();
      delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    }
  });

  it('renders cached usage while live system settings are pending', async () => {
    const original = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation((command, args) =>
      command === 'get_app_settings' ? new Promise(() => {}) : original(command, args),
    );
    render(App);
    expect((await screen.findAllByText('Codex', { exact: true }))[0]).toBeVisible();
    await fireEvent.focus(window);
    expect(mocks.invoke).not.toHaveBeenCalledWith('get_app_settings');
    await openOptions();
    await chooseMenuItem('Settings');
    expect(mocks.invoke).toHaveBeenCalledWith('get_app_settings');
  });

  it.each([true, false])(
    'uses standard subscription quota rows with a capped month=%s',
    async (cappedMonth) => {
      const id = 'sub2api@2';
      const ids = ['daily', 'weekly', 'monthly'];
      const labels = ['Daily', 'Weekly', 'Monthly'];
      const base = providerCatalog.providers[0];
      const metrics = ids.map((sourceId, i) => ({
        ...base.metrics[0],
        id: `${id}.${sourceId}`,
        label: labels[i],
        source: { kind: 'quotaOrValue' as const, sourceId, sessionWindow: false },
      }));
      const catalog = {
        providers: [{ ...base, id, displayName: 'Sub2API', metrics }],
        connectionConfigProviderIds: [id],
      };
      const snapshot = structuredClone(codexState.snapshot!);
      snapshot.providerId = id;
      snapshot.quotas = ids.map((sourceId, i) => {
        const capped = i === 0 || (i === 2 && cappedMonth);
        return {
          ...snapshot.quotas[0],
          id: sourceId,
          label: labels[i],
          usedPercent: capped ? 25 : 0,
          usedValue: 5,
          limitValue: capped ? 20 : null,
          format: capped ? 'percent' : 'unlimitedDollars',
          resetsAt: i === 1 ? '2099-01-01T00:00:00Z' : null,
        };
      });
      const layout = {
        ...settingsState.settings.providers[0],
        id,
        expanded: true,
        metrics: metrics.map(({ id }) => ({
          id,
          enabled: true,
          section: 'alwaysVisible' as const,
          pinned: false,
        })),
      };
      const settings = {
        ...settingsState.settings,
        usageDisplay: 'used' as const,
        providers: [layout],
      };
      const original = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (command, args) =>
        command === 'get_bootstrap_state'
          ? {
              catalog,
              usage: { providers: { [id]: { ...codexState, snapshot } } },
              settings: { ...settingsState, settings },
            }
          : original(command, args),
      );
      render(App);
      await screen.findByRole('heading', { name: 'Daily' });
      const daily = screen.getByRole('region', { name: 'Daily quota' });
      expect(daily.querySelector('.metric__heading')).toHaveTextContent(/^Daily$/);
      expect(daily.querySelector('.metric__reading')).toHaveTextContent('25% used');
      const weekly = screen.getByRole('region', { name: 'Weekly quota' });
      expect(weekly).toHaveClass('metric--no-data');
      expect(weekly).not.toHaveTextContent('$');
      expect(within(weekly).getByRole('progressbar')).not.toHaveAttribute('aria-valuenow');
      expect(within(weekly).getByText('No data')).toBeVisible();
      expect(within(weekly).getByRole('button', { name: /Resets/ })).toBeVisible();
      expect(Boolean(screen.queryByRole('heading', { name: 'Monthly' }))).toBe(cappedMonth);

      const rows = shareCard.buildProviderShareRows(
        new ProviderCatalogIndex(catalog),
        snapshot,
        layout,
        settings,
        Date.now(),
      );
      expect(rows.map((row) => row.label)).toEqual(cappedMonth ? labels : labels.slice(0, 2));
      expect(rows[0]).toMatchObject({ reading: '25% used', headingDetail: null });
      expect(rows[1]).toMatchObject({ reading: 'No data', headingDetail: null, fillPercent: 0 });
    },
  );

  it.each(['subscription', 'admin'])(
    'keeps the recorded 30-day cost in Total Spend for a Sub2API %s connection',
    async (mode) => {
      const id = 'sub2api@2';
      const definition = providerCatalog.providers.find((provider) => provider.id === 'codex')!;
      const metric = {
        ...definition.metrics.find((metric) => metric.id === 'codex.last30')!,
        id: id + '.last30',
      };
      const snapshot = structuredClone(codexState.snapshot!);
      snapshot.providerId = id;
      snapshot.usageHistories = { account: snapshot.usageHistories.localDevice };
      if (mode === 'admin') {
        snapshot.accounts = [
          { id: '7', name: 'Sub2API · Codex · Upstream', snapshot: structuredClone(snapshot) },
        ];
      }
      const original = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (command, args) => {
        if (command !== 'get_bootstrap_state') return original(command, args);
        return {
          catalog: {
            providers: [{ ...definition, id, displayName: 'Sub2API', metrics: [metric] }],
            connectionConfigProviderIds: [id],
          },
          usage: { providers: { [id]: { ...codexState, snapshot } } },
          settings: {
            ...settingsState,
            settings: {
              ...settingsState.settings,
              showTotalSpend: true,
              totalSpendMetric: 'cost',
              totalSpendPeriod: 'last30Days',
              providers: [
                {
                  id,
                  enabled: true,
                  detected: true,
                  expanded: true,
                  metrics: [{ id: metric.id, enabled: true, section: 'onDemand', pinned: false }],
                },
              ],
            },
          },
        };
      });
      const { container } = render(App);
      const total = await screen.findByRole('region', { name: 'Accounts Spend' });
      expect(within(total).getByText('$5.11')).toBeVisible();
      const card = container.querySelector<HTMLElement>(`[data-provider-id="${id}"]`)!;
      const reading = mode === 'admin' ? '$5.11 · 3M tokens' : '3M tokens';
      expect(within(card).getByText(reading)).toBeVisible();
    },
  );

  it.each([0, 1, 3])('renders exactly %i returned upstream accounts', async (count) => {
    const original = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (command, args) => {
      const result = await original(command, args);
      if (command !== 'get_bootstrap_state') return result;
      const bootstrap = structuredClone(result);
      bootstrap.settings.settings.providerNames.codex = 'My configured account';
      const snapshot = bootstrap.usage.providers.codex.snapshot;
      snapshot.accounts = Array.from({ length: count }, (_, index) => ({
        id: String(index + 1),
        name: 'Sub2API · Codex · Same name',
        snapshot: {
          ...structuredClone(snapshot),
          accounts: undefined,
          quotas: snapshot.quotas.map((quota: { usedPercent: number }) => ({
            ...quota,
            usedPercent: 10 + index,
          })),
        },
      }));
      return bootstrap;
    });
    const { container } = render(App);
    await screen.findByRole('region', { name: 'Total Spend' });
    await waitFor(() =>
      expect(container.querySelectorAll('[data-provider-id="codex"]')).toHaveLength(count ? 1 : 0),
    );
    if (count > 0) {
      expect(screen.getAllByRole('heading', { name: 'My configured account' })).toHaveLength(1);
      expect(container.querySelectorAll('[data-provider-id="codex"] .provider-card')).toHaveLength(
        1,
      );
      // Several accounts pinch the card in between them; a single account leaves it plain.
      expect(container.querySelector('[data-provider-id="codex"] .provider-card')).toHaveClass(
        count > 1 ? 'provider-card--notched' : 'provider-card',
      );
      if (count === 1) {
        expect(
          container.querySelector('[data-provider-id="codex"] .provider-card--notched'),
        ).not.toBeInTheDocument();
      }
      expect(screen.queryAllByRole('heading', { name: 'Same name', level: 2 })).toHaveLength(
        count > 1 ? count : 0,
      );
      const header = container.querySelector('[data-provider-id="codex"] > .provider-header')!;
      if (count === 1) {
        expect(header.querySelector('h1 + .plan')).toHaveTextContent('Plus');
        expect(screen.queryByText('Same name')).not.toBeInTheDocument();
      } else {
        expect(header.querySelector('.plan')).not.toBeInTheDocument();
      }
      for (let index = 0; index < count; index++) {
        const card = container.querySelector<HTMLElement>(`[data-account-id="${index + 1}"]`)!;
        if (count > 1) {
          expect(
            within(card).getByRole('heading', { name: 'Same name', level: 2 }),
          ).toBeInTheDocument();
          expect(card.querySelector('.upstream-account-header .plan')).toHaveTextContent('Plus');
          // Each account is a short block: quotas on two lines, then the same arrow as a
          // single card.
          expect(card).toHaveClass('upstream-account--compact');
          expect(card.querySelector('.quota-line')).toBeInTheDocument();
          expect(within(card).getByRole('button', { name: 'Show more' })).toHaveClass(
            'demand-divider',
          );
        } else {
          expect(card.querySelector('.quota-line')).not.toBeInTheDocument();
        }
        expect(within(card).getByRole('progressbar', { name: 'Session used' })).toHaveAttribute(
          'aria-valuenow',
          String(10 + index),
        );
      }
      if (count > 1) {
        // The card's links open under the last account's arrow: one arrow per account,
        // none of the card's own after them.
        const provider = container.querySelector<HTMLElement>('[data-provider-id="codex"]')!;
        expect(provider.querySelectorAll('.demand-divider')).toHaveLength(count);
        const first = container.querySelector<HTMLElement>('[data-account-id="1"]')!;
        await fireEvent.click(within(first).getByRole('button', { name: 'Show more' }));
        expect(
          within(provider).queryByRole('button', { name: 'Status, opens in browser' }),
        ).not.toBeInTheDocument();
        const last = container.querySelector<HTMLElement>(`[data-account-id="${count}"]`)!;
        await fireEvent.click(within(last).getByRole('button', { name: 'Show more' }));
        await fireEvent.click(
          within(last).getByRole('button', { name: 'Status, opens in browser' }),
        );
        expect(mocks.invoke).toHaveBeenCalledWith('open_provider_link', {
          providerId: 'codex',
          linkIndex: 0,
        });
      }
    }
  });

  it.each([false, true])(
    'toggles upstream accounts independently when initially expanded=%s',
    async (expanded) => {
      const original = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (command, args) => {
        const result = await original(command, args);
        if (command !== 'get_bootstrap_state') return result;
        const bootstrap = structuredClone(result);
        bootstrap.settings.settings.providers[0].expanded = expanded;
        const snapshot = bootstrap.usage.providers.codex.snapshot;
        snapshot.accounts = ['first', 'second'].map((id) => ({
          id,
          name: 'Sub2API · Claude · Same name',
          snapshot: { ...structuredClone(snapshot), accounts: undefined },
        }));
        return bootstrap;
      });
      const { container } = render(App);
      await screen.findByRole('heading', { name: 'Codex' });
      const first = container.querySelector<HTMLElement>('[data-account-id="first"]')!;
      const second = container.querySelector<HTMLElement>('[data-account-id="second"]')!;
      const firstToggle = within(first).getByRole('button', {
        name: expanded ? 'Show less' : 'Show more',
      });
      const secondToggle = within(second).getByRole('button', {
        name: expanded ? 'Show less' : 'Show more',
      });
      await fireEvent.click(firstToggle);
      expect(firstToggle).toHaveAttribute('aria-expanded', String(!expanded));
      expect(secondToggle).toHaveAttribute('aria-expanded', String(expanded));
      await fireEvent.click(secondToggle);
      expect(firstToggle).toHaveAttribute('aria-expanded', String(!expanded));
      expect(secondToggle).toHaveAttribute('aria-expanded', String(!expanded));
      await fireEvent.click(firstToggle);
      expect(firstToggle).toHaveAttribute('aria-expanded', String(expanded));
      expect(secondToggle).toHaveAttribute('aria-expanded', String(!expanded));
      expect(mocks.invoke).not.toHaveBeenCalledWith('save_app_settings', expect.anything());
    },
  );

  it.each(
    ['provider', 'first', 'second'].flatMap((target) =>
      [false, true].map((expanded) => ({ target, expanded })),
    ),
  )(
    'shares matching upstream usage from $target with first account expanded=$expanded',
    async ({ target, expanded }) => {
      const original = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (command, args) => {
        const result = await original(command, args);
        if (command !== 'get_bootstrap_state') return result;
        const bootstrap = structuredClone(result);
        const snapshot = bootstrap.usage.providers.codex.snapshot;
        snapshot.accounts = ['first', 'second'].map((id, index) => ({
          id,
          name: `Sub2API · Codex · ${id}@example.com`,
          snapshot: {
            ...structuredClone(snapshot),
            accounts: undefined,
            quotas: snapshot.quotas.map((quota: { usedPercent: number }) => ({
              ...quota,
              usedPercent: 10 + index,
            })),
          },
        }));
        return bootstrap;
      });
      const canvas = document.createElement('canvas');
      vi.spyOn(canvas, 'toBlob').mockImplementation((callback) => callback(new Blob()));
      const renderCard = vi.spyOn(shareCard, 'renderProviderShareCard').mockReturnValue(canvas);
      const buildRows = vi.spyOn(shareCard, 'buildProviderShareRows');
      const writeText = vi.fn().mockResolvedValue(undefined);
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText },
      });
      try {
        const { container } = render(App);
        await screen.findByRole('heading', { name: 'first@example.com' });
        if (expanded) {
          const first = container.querySelector<HTMLElement>('[data-account-id="first"]')!;
          await fireEvent.click(within(first).getByRole('button', { name: 'Show more' }));
        }
        const selector =
          target === 'provider'
            ? '[data-provider-id="codex"] > .provider-header'
            : `[data-provider-id="codex"] [data-account-id="${target}"]`;
        const selected = container.querySelector<HTMLElement>(selector)!;
        // jsdom does not implement innerText.
        for (const card of container.querySelectorAll<HTMLElement>(
          '[data-provider-id], [data-account-id]',
        )) {
          Object.defineProperty(card, 'innerText', { value: card.textContent });
        }
        await fireEvent.contextMenu(selected);
        await chooseMenuItem('Share Screenshot');
        await waitFor(() => expect(renderCard).toHaveBeenCalled());
        const options = renderCard.mock.calls[0][1];
        const expectedAccounts = target === 'provider' ? ['first', 'second'] : [target];
        expect(buildRows.mock.calls.map((call) => call[2].expanded)).toEqual(
          expectedAccounts.map((id) => id === 'first' && expanded),
        );
        expect(options.plan).toBe(target === 'provider' ? null : `${target}@example.com · Plus`);
        expect(
          options.rows.filter((row) => row.kind === 'quota').map((row) => row.fillPercent),
        ).toEqual(
          expectedAccounts.flatMap((id) =>
            id === 'first' ? (expanded ? [90, 90, 0, 0] : [90, 90]) : [89, 89],
          ),
        );
        expect(options.rows.filter((row) => row.kind === 'account')).toEqual(
          target === 'provider'
            ? expectedAccounts.map((id) => ({
                kind: 'account',
                label: `${id}@example.com`,
                plan: 'Plus',
              }))
            : [],
        );
        await waitFor(() => expect(writeText).toHaveBeenCalled());
        for (const id of expectedAccounts) {
          expect(writeText.mock.calls[0][0]).toContain(`${id}@example.com`);
        }
        if (target !== 'provider') {
          expect(writeText.mock.calls[0][0]).not.toContain(
            `${target === 'first' ? 'second' : 'first'}@example.com`,
          );
        }
      } finally {
        renderCard.mockRestore();
        buildRows.mockRestore();
      }
    },
  );

  it('renders quota, total spend, and the 30-day trend from backend data', async () => {
    const { container } = render(App);
    expect(await screen.findByText('Plus')).toBeInTheDocument();
    expect(screen.getByRole('progressbar', { name: 'Session used' })).toHaveAttribute(
      'aria-valuenow',
      '32',
    );
    expect(screen.getByRole('progressbar', { name: 'Weekly used' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Total Spend' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Usage Trend' })).toBeInTheDocument();
    expect(container.querySelector('.spend-ring__label')).toHaveAttribute(
      'data-tooltip',
      '$3.84 · Estimated locally, so it may be off',
    );
    expect(screen.queryByText(`OpenQuota ${import.meta.env.APP_VERSION}`)).not.toBeInTheDocument();
    expect(container.querySelector('.floating-chrome')).not.toBeInTheDocument();
  });

  it('hides a local-only provider in the Accounts view and restores it in Device', async () => {
    render(App);
    expect(await screen.findByRole('group', { name: 'Codex provider' })).toBeInTheDocument();

    await chooseUsageScope('Accounts');
    expect(screen.queryByRole('group', { name: 'Codex provider' })).not.toBeInTheDocument();

    await chooseUsageScope('Device');
    expect(screen.getByRole('group', { name: 'Codex provider' })).toBeInTheDocument();
  });

  it('omits scope prefixes when a provider exposes only one history scope', async () => {
    const expandedSettings: SettingsViewState = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        providers: settingsState.settings.providers.map((provider) =>
          provider.id === 'codex' ? { ...provider, expanded: true } : provider,
        ),
      },
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(liveState);
      if (command === 'get_app_settings') return Promise.resolve(expandedSettings);
      if (command === 'check_for_updates')
        return Promise.resolve({
          available: false,
          currentVersion: '0.1.0',
          version: null,
          body: null,
          installable: true,
          releaseUrl: 'https://github.com/deviffyy/OpenQuota/releases/latest',
        });
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Codex provider' });
    expect(within(provider).getByRole('region', { name: 'Usage Trend' })).toBeInTheDocument();
    expect(
      Array.from(provider.querySelectorAll('.usage-row > span'), (label) =>
        label.textContent?.trim(),
      ),
    ).toEqual(['Today', 'Yesterday', 'Last 30 Days']);
  });

  it('filters only history metrics while keeping provider quotas visible', async () => {
    const dualScopeState = structuredClone(codexState);
    dualScopeState.snapshot!.usageHistories.account = {
      ...structuredClone(dualScopeState.snapshot!.usageHistories.localDevice!),
      today: {
        tokens: 900_000,
        estimatedCostUsd: null,
        costEstimated: false,
        estimateComplete: true,
      },
    };
    const expandedSettings: SettingsViewState = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        totalSpendMetric: 'tokens',
        providers: settingsState.settings.providers.map((provider) =>
          provider.id === 'codex'
            ? {
                ...provider,
                expanded: true,
                metrics: provider.metrics.map((metric) =>
                  metric.id === 'codex.today'
                    ? { ...metric, section: 'alwaysVisible' as const }
                    : metric,
                ),
              }
            : provider,
        ),
      },
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state')
        return Promise.resolve({ providers: { codex: dualScopeState } });
      if (command === 'get_app_settings') return Promise.resolve(expandedSettings);
      if (command === 'check_for_updates')
        return Promise.resolve({
          available: false,
          currentVersion: '0.1.0',
          version: null,
          body: null,
          installable: true,
          releaseUrl: 'https://github.com/deviffyy/OpenQuota/releases/latest',
        });
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Codex provider' });
    expect(screen.getByRole('region', { name: 'Local Device Spend' })).toBeInTheDocument();
    const accountSpend = screen.getByRole('region', { name: 'Accounts Spend' });
    expect(accountSpend).toBeInTheDocument();
    expect(within(accountSpend).getByText('Codex')).toBeInTheDocument();
    expect(accountSpend.querySelectorAll('.spend-ring__segment')).toHaveLength(1);
    expect(within(provider).getByRole('region', { name: 'Device Trend' })).toBeInTheDocument();
    expect(within(provider).getByRole('region', { name: 'Account Trend' })).toBeInTheDocument();
    expect(within(provider).queryByRole('region', { name: 'Usage Trend' })).not.toBeInTheDocument();
    expect(within(provider).getAllByRole('heading', { name: 'Device' })).toHaveLength(2);
    expect(within(provider).getAllByRole('heading', { name: 'Account' })).toHaveLength(2);
    expect(
      Array.from(
        provider.querySelectorAll(
          '.provider-card > section > .metric-render-block .usage-scope-heading span, .provider-card > section > .metric-render-block .trend-row > strong, .provider-card > section > .metric-render-block .usage-row > span',
        ),
        (label) => label.textContent?.trim(),
      ),
    ).toEqual(['Device Trend', 'Account Trend', 'Device', 'Today', 'Account', 'Today']);
    expect(
      Array.from(
        provider.querySelectorAll(
          '.demand-metrics .usage-scope-heading span, .demand-metrics .usage-row > span',
        ),
        (label) => label.textContent?.trim(),
      ),
    ).toEqual(['Device', 'Yesterday', 'Last 30 Days', 'Account', 'Yesterday', 'Last 30 Days']);

    await chooseUsageScope('Accounts');
    expect(provider).toBeInTheDocument();
    expect(provider.closest('.provider-reorder-shell')).toHaveClass(
      'provider-reorder-shell--content-morph',
    );
    for (const block of provider.querySelectorAll('.metric-render-block')) {
      expect(block).toHaveClass('metric-render-block--content-morph');
    }
    for (const metric of provider.querySelectorAll('.metric-context-target')) {
      expect(metric).toHaveClass('metric-context-target--content-morph');
    }
    expect(within(provider).getByRole('progressbar', { name: 'Session used' })).toBeInTheDocument();
    expect(within(provider).getByRole('progressbar', { name: 'Weekly used' })).toBeInTheDocument();
    expect(within(provider).getAllByRole('region', { name: 'Usage Trend' })).toHaveLength(1);
    expect(within(provider).getByRole('region', { name: 'Usage Trend' })).toBeInTheDocument();
    expect(within(provider).getByText('Today')).toBeInTheDocument();

    const accountToday = within(provider).getByText('Today');
    await chooseUsageScope('All');
    expect(accountToday.isConnected).toBe(true);

    await chooseUsageScope('Device');
    expect(provider).toBeInTheDocument();
    expect(within(provider).getByRole('progressbar', { name: 'Weekly used' })).toBeInTheDocument();
    expect(within(provider).getByRole('region', { name: 'Usage Trend' })).toBeInTheDocument();
    expect(within(provider).getByText('Today')).toBeInTheDocument();
  });

  it('preserves interleaved custom metric order in single-scope views for dual-scope providers', async () => {
    const dualScopeState = structuredClone(codexState);
    dualScopeState.snapshot!.usageHistories.account = structuredClone(
      dualScopeState.snapshot!.usageHistories.localDevice!,
    );
    const customSettings: SettingsViewState = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        providers: settingsState.settings.providers.map((provider) =>
          provider.id === 'codex'
            ? {
                ...provider,
                metrics: [
                  { id: 'codex.today', enabled: true, section: 'alwaysVisible', pinned: false },
                  { id: 'codex.session', enabled: true, section: 'alwaysVisible', pinned: true },
                  { id: 'codex.yesterday', enabled: true, section: 'alwaysVisible', pinned: false },
                ],
              }
            : provider,
        ),
      },
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state')
        return Promise.resolve({ providers: { codex: dualScopeState } });
      if (command === 'get_app_settings') return Promise.resolve(customSettings);
      if (command === 'check_for_updates')
        return Promise.resolve({
          available: false,
          currentVersion: '0.1.0',
          version: null,
          body: null,
          installable: true,
          releaseUrl: 'https://github.com/deviffyy/OpenQuota/releases/latest',
        });
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Codex provider' });
    const rowOrder = () =>
      Array.from(
        provider.querySelectorAll(
          '.provider-card > section > .metric-render-block .metric__heading h2, .provider-card > section > .metric-render-block .usage-row > span',
        ),
        (node) => node.textContent?.trim(),
      );

    expect(rowOrder()).toEqual(['Today', 'Yesterday', 'Today', 'Yesterday', 'Session']);

    await chooseUsageScope('Device');
    expect(rowOrder()).toEqual(['Today', 'Session', 'Yesterday']);

    await chooseUsageScope('Accounts');
    expect(rowOrder()).toEqual(['Today', 'Session', 'Yesterday']);

    await chooseUsageScope('All');
    expect(rowOrder()).toEqual(['Today', 'Yesterday', 'Today', 'Yesterday', 'Session']);
  });

  it('toggles floating window mode from the Options menu when a tray is available', async () => {
    render(App);
    await screen.findByText('Plus');

    await openOptions();
    expect(openMenu()!.entries[0]).toEqual(
      expect.objectContaining({ text: 'Keep Window Open', checked: false }),
    );
    await chooseMenuItem('Keep Window Open');
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ windowMode: 'floating' }),
        }),
      ),
    );

    await openOptions();
    expect(openMenu()!.entries[0]).toEqual(
      expect.objectContaining({ text: 'Keep Window Open', checked: true }),
    );
    await chooseMenuItem('Keep Window Open');
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ windowMode: 'popup' }),
        }),
      ),
    );
  });

  it('provides a native drag surface and hide control in floating window mode', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      configurable: true,
      value: {},
    });
    const userAgent = navigator.userAgent;
    Object.defineProperty(navigator, 'userAgent', {
      configurable: true,
      value: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)',
    });
    const defaultInvoke = mocks.invoke.getMockImplementation()!;
    mockInvoke((command: string, args?: InvokeArgs) => {
      if (command === 'get_app_settings')
        return Promise.resolve({
          ...settingsState,
          settings: { ...settingsState.settings, windowMode: 'floating' as const },
        });
      if (command === 'get_panel_resize_edge') return new Promise(() => undefined);
      return defaultInvoke(command, args);
    });

    try {
      const { container } = render(App);
      await screen.findByText('Plus');
      const dragSurface = container.querySelector<HTMLElement>('.floating-chrome__drag');
      expect(dragSurface).toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'Hide OpenQuota' })).toBeInTheDocument();
      expect(screen.getByRole('separator', { name: 'Resize panel height' })).toHaveClass(
        'panel-resize-dragger--bottom',
      );

      await fireEvent.pointerDown(dragSurface!, { button: 0 });
      expect(mocks.startDragging).toHaveBeenCalledOnce();
    } finally {
      delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
      Object.defineProperty(navigator, 'userAgent', { configurable: true, value: userAgent });
    }
  });

  it('refreshes the resize edge after switching from floating window to tray popup', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      configurable: true,
      value: {},
    });
    const userAgent = navigator.userAgent;
    Object.defineProperty(navigator, 'userAgent', {
      configurable: true,
      value: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)',
    });
    let appliedMode: AppSettings['windowMode'] = 'floating';
    const defaultInvoke = mocks.invoke.getMockImplementation()!;
    mockInvoke((command: string, args?: InvokeArgs) => {
      if (command === 'get_app_settings')
        return Promise.resolve({
          ...settingsState,
          settings: { ...settingsState.settings, windowMode: 'floating' as const },
        });
      if (command === 'save_app_settings') {
        appliedMode = args?.settings?.windowMode ?? appliedMode;
        return Promise.resolve({
          ...settingsState,
          settings: args?.settings ?? settingsState.settings,
        });
      }
      if (command === 'get_panel_resize_edge')
        return Promise.resolve(appliedMode === 'floating' ? 'bottom' : 'top');
      return defaultInvoke(command, args);
    });

    try {
      render(App);
      await screen.findByText('Plus');
      expect(screen.getByRole('separator', { name: 'Resize panel height' })).toHaveClass(
        'panel-resize-dragger--bottom',
      );
      await openOptions();
      await chooseMenuItem('Settings');
      await selectOption(screen.getByRole('combobox', { name: 'Window Mode' }), 'Tray Popup');

      await waitFor(() =>
        expect(screen.getByRole('separator', { name: 'Resize panel height' })).toHaveClass(
          'panel-resize-dragger--top',
        ),
      );
    } finally {
      delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
      Object.defineProperty(navigator, 'userAgent', { configurable: true, value: userAgent });
    }
  });

  it('renders Claude and Antigravity independently with provider-specific quota formats', async () => {
    const multiProviderSettings = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        providers: [
          {
            id: 'claude',
            enabled: true,
            detected: true,
            expanded: false,
            metrics: [
              {
                id: 'claude.session',
                enabled: true,
                section: 'alwaysVisible' as const,
                pinned: true,
              },
              {
                id: 'claude.extra',
                enabled: true,
                section: 'alwaysVisible' as const,
                pinned: false,
              },
            ],
          },
          ...settingsState.settings.providers,
          {
            id: 'antigravity',
            enabled: true,
            detected: true,
            expanded: false,
            metrics: [
              {
                id: 'antigravity.geminiPro',
                enabled: true,
                section: 'alwaysVisible' as const,
                pinned: true,
              },
              {
                id: 'antigravity.geminiWeekly',
                enabled: true,
                section: 'alwaysVisible' as const,
                pinned: true,
              },
            ],
          },
        ],
      },
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state')
        return Promise.resolve({
          providers: { claude: claudeState, codex: codexState, antigravity: antigravityState },
        });
      if (command === 'get_app_settings') return Promise.resolve(multiProviderSettings);
      if (command === 'check_for_updates')
        return Promise.resolve({
          available: false,
          currentVersion: '0.1.0',
          version: null,
          body: null,
          installable: true,
          releaseUrl: 'https://github.com/deviffyy/OpenQuota/releases/latest',
        });
      return Promise.resolve(multiProviderSettings);
    });

    render(App);
    expect(await screen.findByRole('heading', { name: 'Claude' })).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Antigravity' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '$37.50 left' })).toBeInTheDocument();
    expect(screen.getAllByRole('progressbar')).toHaveLength(6);
    expect(
      within(screen.getByRole('region', { name: 'Total Spend' })).getByRole('img', {
        name: 'Local-device history from Claude and Codex. No account-wide history available.',
      }),
    ).toBeInTheDocument();

    await chooseUsageScope('Device');
    expect(screen.getByRole('group', { name: 'Claude provider' })).toBeInTheDocument();
    expect(screen.queryByRole('group', { name: 'Antigravity provider' })).not.toBeInTheDocument();

    await chooseUsageScope('Accounts');
    expect(screen.queryByRole('group', { name: 'Claude provider' })).not.toBeInTheDocument();
    expect(screen.queryByRole('group', { name: 'Antigravity provider' })).not.toBeInTheDocument();
  });

  it('renames an observed Claude card from its context menu', async () => {
    const claudeSettings: SettingsViewState = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        providers: [
          {
            id: 'claude',
            enabled: true,
            detected: true,
            expanded: false,
            metrics: [
              { id: 'claude.session', enabled: true, section: 'alwaysVisible', pinned: true },
            ],
          },
        ],
      },
    };
    const claudeUsage: UsageViewState = { providers: { claude: claudeState } };
    mockInvoke((command: string, args?: InvokeArgs) => {
      if (
        command === 'get_usage_state' ||
        command === 'refresh_usage' ||
        command === 'refresh_provider_usage'
      )
        return Promise.resolve(claudeUsage);
      if (command === 'get_app_settings') return Promise.resolve(claudeSettings);
      if (command === 'save_app_settings')
        return Promise.resolve({
          ...claudeSettings,
          settings: args?.settings ?? claudeSettings.settings,
        });
      if (command === 'get_panel_resize_edge') return Promise.resolve('bottom');
      if (command === 'get_panel_height_mode') return Promise.resolve('automatic');
      if (command === 'fit_panel_to_content') return Promise.resolve(true);
      if (command === 'check_for_updates')
        return Promise.resolve({
          available: false,
          currentVersion: '0.1.0',
          version: null,
          body: null,
          installable: true,
          releaseUrl: 'https://github.com/deviffyy/OpenQuota/releases/latest',
        });
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Claude provider' });
    await fireEvent.contextMenu(provider);
    await chooseMenuItem('Rename…');
    const dialog = screen.getByRole('dialog', { name: 'Rename Card' });
    const input = within(dialog).getByRole('textbox', { name: 'Name' });
    await fireEvent.input(input, { target: { value: 'Personal' } });
    await fireEvent.click(within(dialog).getByRole('button', { name: 'Rename' }));

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith('save_app_settings', {
        expectedSettingsRevision: 0,
        expectedAccountRevision: 0,
        settings: expect.objectContaining({ providerNames: { claude: 'Personal' } }),
      }),
    );
    expect(await screen.findByRole('heading', { name: 'Personal' })).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Move Personal' })).toHaveFocus(),
    );
    const savesAfterRename = mocks.invoke.mock.calls.filter(
      ([command]) => command === 'save_app_settings',
    ).length;
    await fireEvent.keyDown(document, { key: 'z', ctrlKey: true });
    await Promise.resolve();
    expect(
      mocks.invoke.mock.calls.filter(([command]) => command === 'save_app_settings'),
    ).toHaveLength(savesAfterRename);
  });

  it('renames an observed extra Claude account card', async () => {
    const providerId = 'claude@1234abcd';
    const extraCatalog = structuredClone(providerCatalog);
    const baseDefinition = extraCatalog.providers.find((provider) => provider.id === 'claude')!;
    extraCatalog.providers.push({
      ...baseDefinition,
      id: providerId,
      displayName: 'Claude — Work',
      fallbackEnabled: false,
      metrics: baseDefinition.metrics.map((metric) => ({
        ...metric,
        id: metric.id.replace('claude.', `${providerId}.`),
      })),
    });
    const extraSettings: SettingsViewState = {
      ...settingsState,
      renamableProviderIds: [providerId],
      settings: {
        ...settingsState.settings,
        providers: [
          {
            id: providerId,
            enabled: true,
            detected: true,
            expanded: false,
            metrics: [
              {
                id: `${providerId}.session`,
                enabled: true,
                section: 'alwaysVisible',
                pinned: true,
              },
            ],
          },
        ],
      },
    };
    const extraState: ProviderViewState = {
      ...claudeState,
      snapshot: claudeState.snapshot
        ? { ...claudeState.snapshot, providerId }
        : claudeState.snapshot,
    };
    const usage: UsageViewState = { providers: { [providerId]: extraState } };
    mockInvoke((command: string, args?: InvokeArgs) => {
      if (command === 'get_usage_state') return Promise.resolve(usage);
      if (command === 'get_app_settings') return Promise.resolve(extraSettings);
      if (command === 'save_app_settings')
        return Promise.resolve({
          ...extraSettings,
          settings: args?.settings ?? extraSettings.settings,
        });
      if (command === 'get_panel_resize_edge') return Promise.resolve('bottom');
      if (command === 'get_panel_height_mode') return Promise.resolve('automatic');
      if (command === 'fit_panel_to_content') return Promise.resolve(true);
      return Promise.resolve();
    }, extraCatalog);

    render(App);
    const provider = await screen.findByRole('group', { name: 'Claude — Work provider' });
    await fireEvent.contextMenu(provider);
    await chooseMenuItem('Rename…');
    const dialog = screen.getByRole('dialog', { name: 'Rename Card' });
    await fireEvent.input(within(dialog).getByRole('textbox', { name: 'Name' }), {
      target: { value: 'Client' },
    });
    await fireEvent.click(within(dialog).getByRole('button', { name: 'Rename' }));

    expect(await screen.findByRole('heading', { name: 'Client' })).toBeInTheDocument();
    expect(mocks.invoke).toHaveBeenCalledWith('save_app_settings', {
      expectedSettingsRevision: 0,
      expectedAccountRevision: 0,
      settings: expect.objectContaining({ providerNames: { [providerId]: 'Client' } }),
    });
  });

  it('persists Total Spend metric and period choices', async () => {
    render(App);
    await screen.findByText('Plus');
    await fireEvent.click(screen.getByRole('button', { name: 'Total Spend Metric' }));
    await chooseMenuItem('Tokens');
    await fireEvent.click(screen.getByRole('button', { name: '30 Days' }));
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ totalSpendPeriod: 'last30Days' }),
        }),
      ),
    );
  });

  it('switches Today, Yesterday, and 30 Days, and All, Device, and Accounts, with Option-Command arrows', async () => {
    const userAgent = navigator.userAgent;
    Object.defineProperty(navigator, 'userAgent', {
      configurable: true,
      value: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)',
    });
    try {
      await checkDashboardShortcuts();
    } finally {
      Object.defineProperty(navigator, 'userAgent', { configurable: true, value: userAgent });
    }
  });

  it('leaves Meta-Alt arrows alone outside macOS', async () => {
    const userAgent = navigator.userAgent;
    Object.defineProperty(navigator, 'userAgent', {
      configurable: true,
      value: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)',
    });
    try {
      render(App);
      await screen.findByText('Plus');
      expect(document.querySelector('.period-switcher')).not.toHaveAttribute('aria-keyshortcuts');
      const scope = screen.getByRole('button', { name: 'Usage Scope' });
      expect(scope).not.toHaveAttribute('aria-keyshortcuts');

      const arrow = new KeyboardEvent('keydown', {
        key: 'ArrowRight',
        altKey: true,
        metaKey: true,
        bubbles: true,
        cancelable: true,
      });
      document.dispatchEvent(arrow);
      await fireEvent.keyDown(document, { key: 'ArrowDown', altKey: true, metaKey: true });
      expect(arrow.defaultPrevented).toBe(false);
      expect(screen.getByRole('button', { name: 'Today' })).toHaveClass('active');
      expect(scope).toHaveTextContent('All');
    } finally {
      Object.defineProperty(navigator, 'userAgent', { configurable: true, value: userAgent });
    }
  });

  it('leaves Option-Command arrows alone while Total Spend is hidden', async () => {
    const userAgent = navigator.userAgent;
    Object.defineProperty(navigator, 'userAgent', {
      configurable: true,
      value: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)',
    });
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(liveState);
      if (command === 'get_app_settings')
        return Promise.resolve({
          ...settingsState,
          settings: { ...settingsState.settings, showTotalSpend: false },
        });
      return Promise.resolve();
    });
    try {
      render(App);
      await screen.findByText('Plus');
      expect(screen.queryByRole('button', { name: 'Usage Scope' })).toBeNull();
      const arrow = new KeyboardEvent('keydown', {
        key: 'ArrowRight',
        altKey: true,
        metaKey: true,
        bubbles: true,
        cancelable: true,
      });
      document.dispatchEvent(arrow);
      for (let step = 0; step < 2; step += 1) {
        await fireEvent.keyDown(document, { key: 'ArrowDown', altKey: true, metaKey: true });
      }
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(arrow.defaultPrevented).toBe(false);
      // Accounts would hide the local-only Codex card.
      expect(screen.getByRole('group', { name: 'Codex provider' })).toBeInTheDocument();
      expect(mocks.invoke).not.toHaveBeenCalledWith('save_app_settings', expect.anything());
    } finally {
      Object.defineProperty(navigator, 'userAgent', { configurable: true, value: userAgent });
    }
  });

  async function checkDashboardShortcuts() {
    render(App);
    await screen.findByText('Plus');
    expect(document.querySelector('.period-switcher')).toHaveAttribute(
      'aria-keyshortcuts',
      'Alt+Meta+ArrowLeft Alt+Meta+ArrowRight',
    );
    const scope = screen.getByRole('button', { name: 'Usage Scope' });
    expect(scope).toHaveAttribute('aria-keyshortcuts', 'Alt+Meta+ArrowUp Alt+Meta+ArrowDown');
    expect(scope).toHaveTextContent('All');
    expect(screen.getByRole('button', { name: 'Today' })).toHaveClass('active');

    await fireEvent.keyDown(document, { key: 'ArrowRight', altKey: true, metaKey: true });
    expect(screen.getByRole('button', { name: 'Yesterday' })).toHaveClass('active');
    await fireEvent.keyDown(document, { key: 'ArrowRight', altKey: true, metaKey: true });
    expect(screen.getByRole('button', { name: '30 Days' })).toHaveClass('active');
    await fireEvent.keyDown(document, { key: 'ArrowRight', altKey: true, metaKey: true });
    expect(screen.getByRole('button', { name: 'Today' })).toHaveClass('active');
    await fireEvent.keyDown(document, { key: 'ArrowLeft', altKey: true, metaKey: true });
    expect(screen.getByRole('button', { name: '30 Days' })).toHaveClass('active');
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ totalSpendPeriod: 'last30Days' }),
        }),
      ),
    );

    await fireEvent.keyDown(document, { key: 'ArrowDown', altKey: true, metaKey: true });
    expect(scope).toHaveTextContent('Device');
    expect(screen.queryByRole('group', { name: 'Codex provider' })).toBeInTheDocument();
    await fireEvent.keyDown(document, { key: 'ArrowDown', altKey: true, metaKey: true });
    expect(scope).toHaveTextContent('Accounts');
    expect(screen.queryByRole('group', { name: 'Codex provider' })).not.toBeInTheDocument();
    await fireEvent.keyDown(document, { key: 'ArrowDown', altKey: true, metaKey: true });
    expect(scope).toHaveTextContent('All');
    expect(screen.getByRole('group', { name: 'Codex provider' })).toBeInTheDocument();
    await fireEvent.keyDown(document, { key: 'ArrowUp', altKey: true, metaKey: true });
    expect(scope).toHaveTextContent('Accounts');

    await fireEvent.keyDown(document, { key: 'ArrowLeft', altKey: true });
    await fireEvent.keyDown(document, { key: 'ArrowUp', metaKey: true });
    expect(screen.getByRole('button', { name: '30 Days' })).toHaveClass('active');
    expect(scope).toHaveTextContent('Accounts');

    const periodSaves = () =>
      mocks.invoke.mock.calls.filter(([command]) => command === 'save_app_settings').length;
    const savesBeforeSettings = periodSaves();
    await openOptions();
    await chooseMenuItem('Settings');
    await screen.findByRole('button', { name: 'Back' });
    await fireEvent.keyDown(document, { key: 'ArrowRight', altKey: true, metaKey: true });
    await fireEvent.keyDown(document, { key: 'ArrowDown', altKey: true, metaKey: true });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(periodSaves()).toBe(savesBeforeSettings);
  }

  it('explains unavailable cost and reveals measured tokens for the same period', async () => {
    mockInvoke((command: string, args?: { settings?: SettingsViewState['settings'] }) => {
      if (command === 'get_usage_state')
        return Promise.resolve({
          providers: {
            codex: {
              ...codexState,
              snapshot: {
                ...codexState.snapshot!,
                usageHistories: {
                  ...codexState.snapshot!.usageHistories,
                  localDevice: {
                    ...codexState.snapshot!.usageHistories.localDevice!,
                    today: {
                      tokens: 2_100_000,
                      estimatedCostUsd: null,
                      costEstimated: true,
                      estimateComplete: false,
                    },
                  },
                },
              },
            },
          },
        });
      if (command === 'get_app_settings') return Promise.resolve(settingsState);
      if (command === 'save_app_settings')
        return Promise.resolve({
          ...settingsState,
          settings: args?.settings ?? settingsState.settings,
        });
      return Promise.resolve(liveState);
    });
    render(App);
    const totalSpend = await screen.findByRole('region', { name: 'Total Spend' });
    expect(
      within(screen.getByRole('region', { name: 'Local Device Spend' })).getByText(
        'No cost data for this period',
      ),
    ).toBeInTheDocument();
    await fireEvent.click(within(totalSpend).getByRole('button', { name: 'Total Spend Metric' }));
    await chooseMenuItem('Tokens');
    expect(within(totalSpend).getByText('Codex')).toBeInTheDocument();
    expect(within(totalSpend).getByText('2.1')).toBeInTheDocument();
    expect(within(totalSpend).getByText('million')).toBeInTheDocument();
    expect(within(totalSpend).getByText('2.1M')).toBeInTheDocument();
    expect(within(totalSpend).queryByText('No data')).not.toBeInTheDocument();
  });

  it('reveals On Demand metrics without losing their saved order', async () => {
    render(App);
    await screen.findByText('Plus');
    expect(screen.queryByText('$3.84 · 2.1M tokens')).not.toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: 'Show more' }));
    expect(screen.getByText('$3.84 · 2.1M tokens')).toBeInTheDocument();
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith('save_app_settings', expect.any(Object)),
    );
  });

  it('keeps neighboring provider values mounted while Codex On Demand morphs', async () => {
    const multiUsage: UsageViewState = {
      providers: { claude: claudeState, codex: codexState },
    };
    const multiSettings: SettingsViewState = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        providers: [
          {
            id: 'claude',
            enabled: true,
            detected: true,
            expanded: false,
            metrics: [
              { id: 'claude.session', enabled: true, section: 'alwaysVisible', pinned: true },
            ],
          },
          settingsState.settings.providers[0],
        ],
      },
    };
    mockInvoke((command: string, args?: InvokeArgs) => {
      if (command === 'get_usage_state') return Promise.resolve(multiUsage);
      if (command === 'get_app_settings') return Promise.resolve(multiSettings);
      if (command === 'save_app_settings')
        return Promise.resolve({
          ...multiSettings,
          settings: args?.settings ?? multiSettings.settings,
        });
      return Promise.resolve();
    });

    render(App);
    const claude = await screen.findByRole('group', { name: 'Claude provider' });
    const codex = screen.getByRole('group', { name: 'Codex provider' });
    const claudeReading = within(claude).getByText('80% left');

    await fireEvent.click(within(codex).getByRole('button', { name: 'Show more' }));

    expect(claudeReading.isConnected).toBe(true);
    expect(within(claude).getByText('80% left')).toBe(claudeReading);
    expect(claude.closest('.provider-reorder-shell')).toHaveClass(
      'provider-reorder-shell--content-morph',
    );
    expect(codex.closest('.provider-reorder-shell')).toHaveClass(
      'provider-reorder-shell--content-morph',
    );
    for (const metric of claude.querySelectorAll('.metric-context-target')) {
      expect(metric).toHaveClass('metric-context-target--content-morph');
    }
  });

  it('uses the compact caret instead of a labeled On Demand divider', async () => {
    render(App);
    const toggle = await screen.findByRole('button', { name: 'Show more' });
    const providerHeader = screen.getByRole('group', { name: 'Drag Codex to reorder' });
    expect(providerHeader).toHaveAttribute('data-reorder-handle');
    expect(providerHeader.closest('.provider-section')).toHaveAttribute(
      'data-reorder-group',
      'dashboard-providers',
    );
    expect(providerHeader).not.toHaveAttribute('draggable');
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(toggle).not.toHaveTextContent('On Demand');
    expect(screen.queryByRole('button', { name: 'Status, opens in browser' })).toBeNull();
    await fireEvent.click(toggle);
    expect(screen.getByRole('button', { name: 'Show less' })).toHaveAttribute(
      'aria-expanded',
      'true',
    );
    await fireEvent.click(screen.getByRole('button', { name: 'Status, opens in browser' }));
    expect(mocks.invoke).toHaveBeenCalledWith('open_provider_link', {
      providerId: 'codex',
      linkIndex: 0,
    });
    expect(screen.getByRole('button', { name: 'Dashboard, opens in browser' })).toBeInTheDocument();
  });

  it('keeps the expander for a provider whose only expanded content is quick links', async () => {
    const linksOnlySettings = structuredClone(settingsState);
    linksOnlySettings.settings.providers[0].metrics =
      linksOnlySettings.settings.providers[0].metrics.map((metric) =>
        metric.section === 'onDemand' ? { ...metric, enabled: false } : metric,
      );
    mockInvoke((command: string, args?: InvokeArgs) => {
      if (command === 'get_usage_state') return Promise.resolve(liveState);
      if (command === 'get_app_settings') return Promise.resolve(linksOnlySettings);
      if (command === 'save_app_settings')
        return Promise.resolve({
          ...linksOnlySettings,
          settings: args?.settings ?? linksOnlySettings.settings,
        });
      return Promise.resolve();
    });

    render(App);
    const toggle = await screen.findByRole('button', { name: 'Show more' });
    expect(screen.queryByRole('button', { name: 'Status, opens in browser' })).toBeNull();

    await fireEvent.click(toggle);

    expect(screen.getByRole('button', { name: 'Status, opens in browser' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Dashboard, opens in browser' })).toBeInTheDocument();
  });

  it('renders the Total Spend ring as separated rounded SVG sectors', async () => {
    render(App);
    expect(await screen.findByRole('region', { name: 'Total Spend' })).toBeInTheDocument();
    await waitFor(() => expect(document.querySelector('.spend-ring svg')).not.toBeNull());
    const segment = document.querySelector('.spend-ring__segment');
    expect(segment?.tagName).toBe('path');
    expect(segment?.getAttribute('d')).toMatch(/^M .* A .* Q .* Z$/);
    expect(document.querySelector('.spend-ring__track')).toBeNull();
    expect(document.querySelector('.period-switcher__selection')).not.toBeNull();
  });

  it('opens Customize and exposes the two-section metric layout', async () => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Customize');
    expect(screen.getByRole('heading', { name: 'Customize' })).toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: 'Customize codex' }));
    expect(screen.getByRole('group', { name: 'Always Visible metrics' })).toBeInTheDocument();
    expect(screen.getByRole('group', { name: 'On Demand metrics' })).toBeInTheDocument();
  });

  it('resets one provider through the backend metric catalog', async () => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Customize');
    await fireEvent.click(screen.getByRole('button', { name: 'Customize codex' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Reset Codex' }));

    expect(mocks.invoke).toHaveBeenCalledWith('reset_provider_customization', {
      providerId: 'codex',
      expectedSettingsRevision: 0,
      expectedAccountRevision: 0,
    });
  });

  it('enforces the two-pinned-metrics limit in Customize', async () => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Customize');
    await fireEvent.click(screen.getByRole('button', { name: 'Customize codex' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Pin Today' }));
    expect(screen.getByText('Up to 2 stars per provider')).toBeInTheDocument();
  });

  it('persists Used/Left changes made directly from a quota row', async () => {
    render(App);
    await screen.findByText('Plus');
    await fireEvent.click(screen.getByRole('button', { name: '68% left' }));
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({ settings: expect.objectContaining({ usageDisplay: 'used' }) }),
      ),
    );
  });

  it('persists compact density from Settings', async () => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Settings');
    await selectOption(screen.getByRole('combobox', { name: 'Density' }), 'Compact');
    await selectOption(screen.getByRole('combobox', { name: 'Time Format' }), '24-hour');
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({ settings: expect.objectContaining({ density: 'compact' }) }),
      ),
    );
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ timeFormat: 'twentyFourHour' }),
        }),
      ),
    );
  });

  it('persists the log level and exposes only the backend-owned log location', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Settings');
    await selectOption(screen.getByRole('combobox', { name: 'Log Level' }), 'Debug');
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({ settings: expect.objectContaining({ logLevel: 'debug' }) }),
      ),
    );

    await fireEvent.click(screen.getByRole('button', { name: 'Copy Log Path' }));
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith('C:\\OpenQuota\\logs\\OpenQuota.log'),
    );
    expect(mocks.invoke).toHaveBeenCalledWith('get_log_path');
    expect(screen.getByRole('status')).toHaveTextContent('Log path copied');

    const headings = screen
      .getAllByRole('heading', { level: 2 })
      .map((heading) => heading.textContent?.trim());
    expect(headings.indexOf('Advanced')).toBeLessThan(headings.indexOf('Updates'));
    expect(headings).not.toContain('Data');
    expect(screen.queryByText('Application Data')).not.toBeInTheDocument();

    await fireEvent.click(
      screen.getByRole('button', {
        name: /Reveal in Finder|Reveal in File Explorer|Open Containing Folder/,
      }),
    );
    expect(mocks.invoke).toHaveBeenCalledWith('open_log_folder');
  });

  it('aligns the frosted backdrop and preserves its image on move events', async () => {
    render(App);
    await screen.findByText('Plus');
    await waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith('replay_panel_backdrop'));
    const registration = mocks.listen.mock.calls.find(([name]) => name === 'panel-backdrop');
    expect(registration).toBeDefined();
    const receive = registration![1];
    const root = document.documentElement;
    const payload = {
      x: 80,
      y: 100,
      width: 480,
      height: 1080,
      image: 'data:image/png;base64,AAAA',
      composited: true,
    };
    try {
      receive({ payload });
      expect(root.classList.contains('frosted')).toBe(true);
      expect(root.classList.contains('composited')).toBe(true);
      expect(root.style.getPropertyValue('--backdrop-position')).toBe('-80px -100px');
      expect(root.style.getPropertyValue('--backdrop-size')).toBe('480px 1080px');
      const image = root.style.getPropertyValue('--backdrop-image');
      receive({ payload: { ...payload, x: 90, image: null, composited: false } });
      expect(root.classList.contains('composited')).toBe(false);
      expect(root.style.getPropertyValue('--backdrop-position')).toBe('-90px -100px');
      expect(root.style.getPropertyValue('--backdrop-image')).toBe(image);
      receive({ payload: { ...payload, image: '' } });
      expect(root.classList.contains('frosted')).toBe(false);
      expect(root.style.getPropertyValue('--backdrop-image')).toBe('none');
    } finally {
      root.classList.remove('frosted', 'composited');
      for (const name of ['--backdrop-image', '--backdrop-position', '--backdrop-size']) {
        root.style.removeProperty(name);
      }
    }
  });

  it('shows log action failures inside the Advanced card', async () => {
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: vi.fn().mockResolvedValue(undefined) },
    });
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Settings');

    mocks.invoke.mockRejectedValueOnce(new Error('log path unavailable'));
    await fireEvent.click(screen.getByRole('button', { name: 'Copy Log Path' }));

    expect(await screen.findByRole('alert')).toHaveTextContent(
      "Couldn't copy the log path to the clipboard.",
    );
  });

  it('shows the detected Linux fallback mode in Settings', async () => {
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(liveState);
      if (command === 'get_app_settings')
        return Promise.resolve({
          ...settingsState,
          trayAvailable: false,
          platformSummary: 'GNOME · Wayland · standalone window',
        });
      if (command === 'check_for_updates')
        return Promise.resolve({
          available: false,
          currentVersion: '0.1.0',
          version: null,
          body: null,
          installable: true,
          releaseUrl: 'https://github.com/deviffyy/OpenQuota/releases/latest',
        });
      return Promise.resolve();
    });
    render(App);
    await screen.findByText('Plus');
    expect(screen.getByRole('button', { name: 'Close OpenQuota' })).toBeInTheDocument();
    await openOptions();
    expect(menuLabels()).not.toContain('Keep Window Open');
    await chooseMenuItem('Settings');
    expect(screen.getByText('GNOME · Wayland · standalone window')).toBeInTheDocument();
    expect(screen.queryByRole('combobox', { name: 'Window Mode' })).not.toBeInTheDocument();
  });

  it('records a global shortcut and requests notification permission', async () => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Settings');
    const recorder = screen.getByRole('button', { name: 'Record Shortcut' });
    await fireEvent.click(recorder);
    expect(recorder).toHaveAttribute('aria-pressed', 'true');
    await fireEvent.blur(recorder);
    expect(recorder).toHaveAttribute('aria-pressed', 'false');
    await fireEvent.click(recorder);
    expect(await fireEvent.keyDown(recorder, { key: 'Tab' })).toBe(true);
    expect(recorder).toHaveAttribute('aria-pressed', 'false');
    await fireEvent.click(recorder);
    await fireEvent.keyDown(recorder, { key: 'Q', code: 'KeyQ', ctrlKey: true, shiftKey: true });
    await fireEvent.click(screen.getByRole('checkbox', { name: /Almost Out/ }));
    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ globalShortcut: 'Ctrl+Shift+Q' }),
        }),
      );
      expect(mocks.invoke).toHaveBeenCalledWith('request_notification_permission');
    });
    expect(screen.getByRole('checkbox', { name: /Almost Out/ })).toBeChecked();
  });

  it.each([
    ['100% Usage', 'fullyUsed'],
    ['Usage Reset', 'usageReset'],
  ])('saves the %s notification preference and requests permission', async (label, key) => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Settings');
    await fireEvent.click(screen.getByRole('checkbox', { name: new RegExp(label) }));
    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({
            notifications: expect.objectContaining({ [key]: true }),
          }),
        }),
      );
      expect(mocks.invoke).toHaveBeenCalledWith('request_notification_permission');
    });
    expect(screen.getByRole('checkbox', { name: new RegExp(label) })).toBeChecked();
  });

  it('confirms a full settings reset without deleting credentials or usage data', async () => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Settings');
    const trigger = screen.getByRole('button', { name: 'Reset All Settings…' });
    trigger.focus();
    await fireEvent.click(trigger);

    const dialog = screen.getByRole('alertdialog', { name: 'Reset All Settings?' });
    expect(dialog).toHaveTextContent(
      'Provider sign-ins, API keys, and usage history stay in place.',
    );
    expect(mocks.invoke).not.toHaveBeenCalledWith('reset_all_settings', expect.anything());
    const cancel = screen.getByRole('button', { name: 'Cancel' });
    await waitFor(() => expect(cancel).toHaveFocus());
    await fireEvent.click(cancel);
    await waitFor(() => expect(trigger).toHaveFocus());

    await fireEvent.click(trigger);
    await fireEvent.click(screen.getByRole('button', { name: 'Reset All' }));
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith('reset_all_settings', {
        expectedSettingsRevision: 0,
        expectedAccountRevision: 0,
      }),
    );
    expect(await screen.findByRole('status')).toHaveTextContent('All settings restored');
  });

  it('keeps the reset panel mode when an older mode read finishes late', async () => {
    let resolvePanelMode: ((mode: 'manual') => void) | undefined;
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(liveState);
      if (command === 'get_app_settings') return Promise.resolve(settingsState);
      if (command === 'reset_all_settings')
        return Promise.resolve({ ...settingsState, settingsRevision: 1 });
      if (command === 'get_panel_height_mode')
        return new Promise<'manual'>((resolve) => (resolvePanelMode = resolve));
      if (command === 'get_panel_resize_edge') return Promise.resolve('top');
      if (command === 'fit_panel_to_content') return Promise.resolve(true);
      if (command === 'check_for_updates')
        return Promise.resolve({
          available: false,
          currentVersion: '0.1.0',
          version: null,
          body: null,
          installable: true,
          releaseUrl: 'https://github.com/deviffyy/OpenQuota/releases/latest',
        });
      return Promise.resolve();
    });
    (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
    try {
      render(App);
      await screen.findByText('Plus');
      await openOptions();
      await chooseMenuItem('Settings');
      await fireEvent.click(screen.getByRole('button', { name: 'Reset All Settings…' }));
      await fireEvent.click(screen.getByRole('button', { name: 'Reset All' }));
      await waitFor(() =>
        expect(mocks.invoke).toHaveBeenCalledWith('reset_all_settings', {
          expectedSettingsRevision: 0,
          expectedAccountRevision: 0,
        }),
      );
      await screen.findByText('All settings restored');
      resolvePanelMode?.('manual');
      await Promise.resolve();
      expect(screen.getByRole('combobox', { name: 'Panel Height' })).toHaveDisplayValue(
        'Automatic',
      );
      await waitFor(() =>
        expect(
          mocks.invoke.mock.calls.filter(([command]) => command === 'get_panel_resize_edge').length,
        ).toBeGreaterThanOrEqual(2),
      );
    } finally {
      delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    }
  });

  it('offers system settings only when enabled notifications are blocked', async () => {
    mockInvoke((command: string, args?: { settings?: SettingsViewState['settings'] }) => {
      if (command === 'get_usage_state') return Promise.resolve(liveState);
      if (command === 'get_app_settings')
        return Promise.resolve({
          ...settingsState,
          notificationPermission: 'denied',
          settings: {
            ...settingsState.settings,
            notifications: { ...settingsState.settings.notifications, almostOut: true },
          },
        });
      if (command === 'save_app_settings')
        return Promise.resolve({
          ...settingsState,
          notificationPermission: 'denied',
          settings: args?.settings ?? settingsState.settings,
        });
      if (command === 'open_notification_settings') return Promise.resolve();
      return Promise.reject(new Error(`unexpected command ${command}`));
    });

    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Settings');
    expect(screen.getByText('Notifications are blocked')).toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: 'Open Settings' }));
    expect(mocks.invoke).toHaveBeenCalledWith('open_notification_settings');
  });

  it('preserves cached values and exposes a retryable stale refresh error', async () => {
    mockInvoke((command: string) => {
      if (command === 'get_usage_state')
        return Promise.resolve({
          providers: {
            codex: {
              ...codexState,
              source: 'cache',
              stale: true,
              error: 'Could not connect to Codex.',
              errorKind: 'network',
            },
          },
        });
      if (command === 'get_app_settings') return Promise.resolve(settingsState);
      if (command === 'refresh_provider_usage') return Promise.resolve(liveState);
      return Promise.resolve(liveState);
    });
    render(App);
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not connect to Codex.');
    const outdated = screen.getByText((_, element) =>
      Boolean(element?.classList.contains('status-badge')),
    );
    expect(outdated).toHaveAttribute('data-tooltip', expect.stringMatching(/^Last updated/));
    expect(outdated).toHaveTextContent(/^Outdated\. Last updated/);
    const retry = screen.getByRole('button', { name: 'Retry Codex' });
    retry.focus();
    await fireEvent.click(retry);
    expect(mocks.invoke).toHaveBeenCalledWith('refresh_provider_usage', { providerId: 'codex' });
    await waitFor(() =>
      expect(screen.getByRole('group', { name: 'Codex provider' })).toHaveFocus(),
    );
  });

  it('supports manual refresh and popup close shortcuts', async () => {
    render(App);
    await screen.findByText('Plus');
    await fireEvent.keyDown(document, { key: 'r', metaKey: true });
    await waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith('refresh_usage'));
    await openOptions();
    expect(openMenu()!.entries).toContainEqual(
      expect.objectContaining({ text: 'Refresh All', accelerator: 'CmdOrCtrl+R' }),
    );
    await fireEvent.keyDown(document, { key: 'Escape' });
    expect(mocks.invoke).toHaveBeenCalledWith('dismiss_main_window');
  });

  it('returns from pages with a Back button using the platform back shortcut', async () => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    await chooseMenuItem('Customize');
    expect(await screen.findByRole('button', { name: 'Back' })).toHaveAttribute(
      'aria-keyshortcuts',
      'Alt+ArrowLeft',
    );

    await fireEvent.keyDown(document, { key: 'ArrowLeft', altKey: true });

    expect(screen.getByRole('group', { name: 'Codex provider' })).toBeInTheDocument();
  });

  it('lets reset details consume Escape before the popup shortcut', async () => {
    render(App);
    await screen.findByText('Plus');
    await fireEvent.click(screen.getByRole('button', { name: 'Show more' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' }));
    await fireEvent.click(screen.getAllByRole('button', { name: /Use reset expiring/ })[0]);

    const cancel = screen.getByRole('button', { name: 'Cancel' });
    await waitFor(() => expect(cancel).toHaveFocus());
    await fireEvent.keyDown(cancel, { key: 'Escape' });

    expect(screen.queryByText('Use this reset?')).not.toBeInTheDocument();
    const dialog = screen.getByRole('dialog', { name: 'Rate Limit Resets details' });
    expect(dialog).toBeVisible();
    const restoredUse = screen.getAllByRole('button', { name: /Use reset expiring/ })[0];
    await waitFor(() => expect(restoredUse).toHaveFocus());
    expect(mocks.invoke).not.toHaveBeenCalledWith('dismiss_main_window');

    await fireEvent.keyDown(restoredUse, { key: 'Escape' });
    expect(
      screen.queryByRole('dialog', { name: 'Rate Limit Resets details' }),
    ).not.toBeInTheDocument();
    expect(mocks.invoke).not.toHaveBeenCalledWith('dismiss_main_window');
  });

  it('refreshes only the provider selected in a context menu', async () => {
    let finishRefresh: ((state: UsageViewState) => void) | undefined;
    const refreshResult = new Promise<UsageViewState>((resolve) => (finishRefresh = resolve));
    const multiProviderState: UsageViewState = {
      providers: { codex: codexState, claude: claudeState },
      lastFullRefreshAt: new Date(Date.now() - 240_000).toISOString(),
    };
    const multiProviderSettings: SettingsViewState = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        showTotalSpend: false,
        providers: [
          ...settingsState.settings.providers,
          {
            id: 'claude',
            enabled: true,
            detected: true,
            expanded: false,
            metrics: [
              {
                id: 'claude.session',
                enabled: true,
                section: 'alwaysVisible' as const,
                pinned: true,
              },
            ],
          },
        ],
      },
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(multiProviderState);
      if (command === 'get_app_settings') return Promise.resolve(multiProviderSettings);
      if (command === 'refresh_provider_usage') return refreshResult;
      return Promise.resolve();
    });

    render(App);
    await screen.findByRole('group', { name: 'Claude provider' });
    const codex = screen.getByRole('group', { name: 'Codex provider' });
    const claude = screen.getByRole('group', { name: 'Claude provider' });
    await fireEvent.contextMenu(codex, {
      clientX: 120,
      clientY: 180,
    });
    await chooseMenuItem('Refresh Codex');

    expect(mocks.invoke).toHaveBeenCalledWith('refresh_provider_usage', { providerId: 'codex' });
    expect(within(codex).getByLabelText('Refreshing')).toBeInTheDocument();
    expect(within(claude).queryByLabelText('Refreshing')).not.toBeInTheDocument();

    finishRefresh?.(multiProviderState);
    await waitFor(() =>
      expect(within(codex).queryByLabelText('Refreshing')).not.toBeInTheDocument(),
    );
  });

  it('keeps the full-refresh schedule when a provider refresh fails to start', async () => {
    const state = {
      ...liveState,
      lastFullRefreshAt: new Date(Date.now() - 240_000).toISOString(),
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(state);
      if (command === 'get_app_settings') return Promise.resolve(settingsState);
      if (command === 'refresh_provider_usage') return Promise.reject(new Error('offline'));
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Codex provider' });
    await fireEvent.contextMenu(provider, { clientX: 120, clientY: 180 });
    await chooseMenuItem('Refresh Codex');

    expect(await screen.findByText('Codex usage could not be refreshed.')).toBeInTheDocument();
    expect(within(provider).queryByLabelText('Refreshing')).not.toBeInTheDocument();
  });

  it('keeps the Claude card structure stable while optional quota data refreshes', async () => {
    let finishRefresh: ((state: UsageViewState) => void) | undefined;
    const refreshResult = new Promise<UsageViewState>((resolve) => (finishRefresh = resolve));
    const initialClaude: ProviderViewState = {
      ...claudeState,
      snapshot: {
        ...claudeState.snapshot!,
        quotas: claudeState.snapshot!.quotas.filter((quota) => quota.id !== 'extra'),
      },
    };
    const initialState: UsageViewState = { providers: { claude: initialClaude } };
    const refreshedState: UsageViewState = { providers: { claude: claudeState } };
    const claudeSettings: SettingsViewState = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        showTotalSpend: false,
        providers: [
          {
            id: 'claude',
            enabled: true,
            detected: true,
            expanded: false,
            metrics: [
              {
                id: 'claude.session',
                enabled: true,
                section: 'alwaysVisible',
                pinned: true,
              },
              {
                id: 'claude.extra',
                enabled: true,
                section: 'alwaysVisible',
                pinned: false,
              },
            ],
          },
        ],
      },
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(initialState);
      if (command === 'get_app_settings') return Promise.resolve(claudeSettings);
      if (command === 'refresh_usage') return refreshResult;
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Claude provider' });
    const card = within(provider).getByRole('region', { name: 'Claude usage' });
    const extraRow = within(provider).getByRole('group', { name: 'Extra Usage options' });
    expect(within(extraRow).getByText('No data')).toBeInTheDocument();
    const statusSlot = provider.querySelector('.provider-status-slot');
    expect(statusSlot).toBeInTheDocument();
    expect(statusSlot).not.toHaveClass('active');

    await openOptions();
    await chooseMenuItem('Refresh All');
    expect(await within(provider).findByLabelText('Refreshing')).toBeInTheDocument();
    expect(statusSlot).toHaveClass('active');
    expect(within(provider).getByRole('region', { name: 'Claude usage' })).toBe(card);
    expect(within(provider).getByRole('group', { name: 'Extra Usage options' })).toBe(extraRow);

    finishRefresh?.(refreshedState);
    await waitFor(() => expect(within(extraRow).queryByText('No data')).not.toBeInTheDocument());
    expect(within(provider).getByRole('region', { name: 'Claude usage' })).toBe(card);
    expect(within(provider).getByRole('group', { name: 'Extra Usage options' })).toBe(extraRow);
    expect(statusSlot).not.toHaveClass('active');
  });

  it('keeps provider chrome and card alignment while initial Claude usage is loading', async () => {
    const pendingClaude: ProviderViewState = {
      source: 'none',
      refreshing: true,
      stale: false,
      error: null,
      errorKind: null,
      lastAttemptAt: null,
      snapshot: null,
    };
    const claudeSettings: SettingsViewState = {
      ...settingsState,
      settings: {
        ...settingsState.settings,
        showTotalSpend: false,
        providers: [
          {
            id: 'claude',
            enabled: true,
            detected: true,
            expanded: false,
            metrics: [
              {
                id: 'claude.session',
                enabled: true,
                section: 'alwaysVisible',
                pinned: true,
              },
              {
                id: 'claude.weekly',
                enabled: true,
                section: 'alwaysVisible',
                pinned: true,
              },
            ],
          },
        ],
      },
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state')
        return Promise.resolve({ providers: { claude: pendingClaude } });
      if (command === 'get_app_settings') return Promise.resolve(claudeSettings);
      return new Promise(() => undefined);
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Claude provider' });
    const card = within(provider).getByRole('region', { name: 'Claude usage' });

    expect(within(provider).getByRole('heading', { name: 'Claude' })).toBeInTheDocument();
    expect(within(provider).getByLabelText('Refreshing')).toBeInTheDocument();
    expect(card).toHaveClass('provider-card');
    expect(card).toHaveAttribute('aria-busy', 'true');
    const session = within(card).getByRole('group', { name: 'Session options' });
    const weekly = within(card).getByRole('group', { name: 'Weekly options' });
    expect(within(session).getByText('No data')).toBeInTheDocument();
    expect(within(weekly).getByText('No data')).toBeInTheDocument();
    expect(within(card).queryByText('Reading Claude usage…')).toBeNull();
    const toggle = within(card).getByRole('button', { name: 'Show more' });
    expect(within(card).queryByRole('button', { name: 'Status, opens in browser' })).toBeNull();

    await fireEvent.click(toggle);

    expect(
      within(card).getByRole('button', { name: 'Status, opens in browser' }),
    ).toBeInTheDocument();
  });

  it('shows configured metric rows before a provider has produced any state', async () => {
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve({ providers: {} });
      if (command === 'get_app_settings') return Promise.resolve(settingsState);
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Codex provider' });
    const card = within(provider).getByRole('region', { name: 'Codex usage' });

    expect(within(provider).queryByLabelText('Refreshing')).toBeNull();
    expect(card).not.toHaveAttribute('aria-busy');
    expect(
      within(within(card).getByRole('group', { name: 'Session options' })).getByText('No data'),
    ).toBeInTheDocument();
    expect(
      within(within(card).getByRole('group', { name: 'Weekly options' })).getByText('No data'),
    ).toBeInTheDocument();
  });

  it('keeps a snapshot-less provider error visible alongside its no-data metric rows', async () => {
    const failedCodex: ProviderViewState = {
      source: 'none',
      refreshing: false,
      stale: false,
      error: 'Sign in to Codex to load usage.',
      errorKind: 'authentication',
      lastAttemptAt: new Date().toISOString(),
      snapshot: null,
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state')
        return Promise.resolve({ providers: { codex: failedCodex } });
      if (command === 'get_app_settings') return Promise.resolve(settingsState);
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'Codex provider' });
    const card = within(provider).getByRole('region', { name: 'Codex usage' });

    expect(within(provider).getByRole('alert')).toHaveTextContent(
      'Sign in to Codex to load usage.',
    );
    expect(
      within(provider).queryByRole('button', { name: 'Configure Codex' }),
    ).not.toBeInTheDocument();
    expect(within(provider).getByRole('button', { name: 'Retry Codex' })).toBeInTheDocument();
    expect(provider.querySelector('.provider-status-slot')).toHaveClass('active');
    expect(
      within(within(card).getByRole('group', { name: 'Session options' })).getByText('No data'),
    ).toBeInTheDocument();
  });

  it('offers configuration when an API-key provider needs authentication', async () => {
    const definition = providerCatalog.providers.find((provider) => provider.id === 'openrouter')!;
    const failedOpenRouter: ProviderViewState = {
      source: 'none',
      refreshing: false,
      stale: false,
      error: 'Add an OpenRouter API key in Customize to view usage.',
      errorKind: 'authentication',
      lastAttemptAt: new Date().toISOString(),
      snapshot: null,
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state')
        return Promise.resolve({ providers: { openrouter: failedOpenRouter } });
      if (command === 'get_app_settings')
        return Promise.resolve({
          ...settingsState,
          settings: {
            ...settingsState.settings,
            providers: [
              {
                id: 'openrouter',
                enabled: true,
                detected: false,
                expanded: false,
                metrics: definition.metrics.map((metric) => ({
                  id: metric.id,
                  enabled: metric.defaultEnabled,
                  section: metric.defaultSection,
                  pinned: metric.defaultPinned,
                })),
              },
            ],
          },
        });
      if (command === 'get_provider_api_key_state')
        return Promise.resolve({ providerId: 'openrouter', status: 'notSet' });
      return Promise.resolve();
    });

    render(App);
    const provider = await screen.findByRole('group', { name: 'OpenRouter provider' });
    await fireEvent.click(within(provider).getByRole('button', { name: 'Configure OpenRouter' }));
    expect(await screen.findByRole('region', { name: 'OpenRouter API Key' })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Back' })).toHaveFocus());
  });

  it('restores stable provider chrome when a refresh request fails to start', async () => {
    const state = {
      ...liveState,
      lastFullRefreshAt: new Date(Date.now() - 240_000).toISOString(),
    };
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(state);
      if (command === 'get_app_settings') return Promise.resolve(settingsState);
      if (command === 'refresh_usage') return Promise.reject(new Error('offline'));
      return Promise.resolve();
    });
    render(App);
    const provider = await screen.findByRole('group', { name: 'Codex provider' });
    const card = within(provider).getByRole('region', { name: 'Codex usage' });
    await openOptions();
    await chooseMenuItem('Refresh All');
    await waitFor(() =>
      expect(within(provider).queryByLabelText('Refreshing')).not.toBeInTheDocument(),
    );
    expect(within(provider).getByRole('region', { name: 'Codex usage' })).toBe(card);
    expect(provider.querySelector('.provider-status-slot')).not.toHaveClass('active');
    expect(screen.getByText('OpenQuota could not start a provider refresh.')).toBeInTheDocument();
  });

  it('shows the Settings and Quit shortcuts in the Options menu and handles Ctrl+Q', async () => {
    render(App);
    await screen.findByText('Plus');
    await openOptions();
    const entries = openMenu()!.entries;
    expect(entries).toContainEqual(
      expect.objectContaining({ text: 'Settings', accelerator: 'CmdOrCtrl+,' }),
    );
    expect(entries).toContainEqual(
      expect.objectContaining({ text: 'Quit OpenQuota', accelerator: 'CmdOrCtrl+Q' }),
    );

    await fireEvent.keyDown(document, { key: 'q', ctrlKey: true });
    expect(mocks.invoke).toHaveBeenCalledWith('quit_app');
  });

  it('opens Options at the pointer on a right click of the dashboard only', async () => {
    render(App);
    await screen.findByText('Plus');
    await fireEvent.contextMenu(document.querySelector('.content')!, {
      clientX: 240,
      clientY: 600,
    });

    expect(menuLabels()).toEqual([
      'Keep Window Open',
      '-',
      'Refresh All',
      '-',
      'Customize',
      'Settings',
      '-',
      'Share Screenshot',
      'Check for Updates…',
      '-',
      'About OpenQuota',
      'Quit OpenQuota',
    ]);
    expect(openMenu()!.at).toEqual({ x: 240, y: 600 });
    // Share Screenshot is a submenu of the enabled providers.
    const share = openMenu()!.entries.find(
      (entry) => entry !== 'separator' && entry.text === 'Share Screenshot',
    );
    expect(
      share !== 'separator' && share?.items?.map((item) => item !== 'separator' && item.text),
    ).toContain('Codex');

    await chooseMenuItem('Check for Updates…');
    expect(openMenu()).toBeNull();

    // Total Spend opens its own menu, wherever on the card.
    const renderTotal = vi
      .spyOn(shareCard, 'renderTotalSpendShareCard')
      .mockReturnValue(document.createElement('canvas'));
    await fireEvent.contextMenu(document.querySelector('.spend-ring__label')!, {
      clientX: 80,
      clientY: 90,
    });
    expect(menuLabels()).toEqual(['Share Screenshot']);
    expect(openMenu()!.at).toEqual({ x: 80, y: 90 });
    await chooseMenuItem('Share Screenshot');
    expect(renderTotal).toHaveBeenCalled();
    renderTotal.mockRestore();

    await fireEvent.keyDown(document, { key: ',', ctrlKey: true });
    await screen.findByRole('heading', { name: 'Settings' });
    await fireEvent.contextMenu(document.querySelector('.content')!);
    expect(openMenu()).toBeNull();
  });

  it('copies the text fallback when the WebView rejects an image clipboard write', async () => {
    const canvas = document.createElement('canvas');
    vi.spyOn(canvas, 'toBlob').mockImplementation((callback) => callback(new Blob()));
    const renderTotal = vi.spyOn(shareCard, 'renderTotalSpendShareCard').mockReturnValue(canvas);
    const write = vi.fn().mockRejectedValue(new Error('image/png unsupported'));
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal(
      'ClipboardItem',
      class {
        constructor(readonly items: Record<string, Blob>) {}
      },
    );
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { write, writeText },
    });
    try {
      render(App);
      await screen.findByText('Plus');
      const card = document.querySelector<HTMLElement>('[data-total-spend]')!;
      // jsdom does not implement innerText.
      Object.defineProperty(card, 'innerText', { value: card.textContent });
      await fireEvent.contextMenu(document.querySelector('.spend-ring__label')!);
      await chooseMenuItem('Share Screenshot');

      await waitFor(() => expect(writeText).toHaveBeenCalled());
      expect(write).toHaveBeenCalledOnce();
      expect(await screen.findByText('Copied to clipboard')).toBeInTheDocument();
      expect(screen.queryByText('Total Spend screenshot could not be copied.')).toBeNull();
    } finally {
      renderTotal.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it('honors Reduce Motion without overriding a manually sized native panel', async () => {
    const originalMatchMedia = window.matchMedia;
    const defaultInvoke = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation((command: string, args?: InvokeArgs) => {
      if (command === 'get_panel_height_mode') return Promise.resolve('manual');
      return defaultInvoke(command, args);
    });
    window.matchMedia = vi.fn().mockReturnValue({
      matches: true,
      media: '(prefers-reduced-motion: reduce)',
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    });
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      configurable: true,
      value: {},
    });
    try {
      render(App);
      await waitFor(() => expect(document.documentElement).toHaveAttribute('data-reduced-motion'));
      await screen.findByText('Plus');
      await openOptions();
      await chooseMenuItem('Settings');
      await waitFor(() =>
        expect(screen.getByRole('combobox', { name: 'Panel Height' })).toHaveDisplayValue('Manual'),
      );
      await fireEvent.click(screen.getByLabelText('Back'));
      mocks.invoke.mockClear();
      await fireEvent.click(screen.getByRole('button', { name: 'Show more' }));
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(mocks.invoke).not.toHaveBeenCalledWith('fit_panel_to_content', expect.anything());
    } finally {
      delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
      window.matchMedia = originalMatchMedia;
    }
  });

  it('lets the app preference reduce animations independently of the system setting', async () => {
    const originalMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockReturnValue({
      matches: false,
      media: '(prefers-reduced-motion: reduce)',
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    });
    mockInvoke((command: string, args?: InvokeArgs) => {
      if (command === 'get_usage_state') return Promise.resolve(liveState);
      if (command === 'get_app_settings')
        return Promise.resolve({
          ...settingsState,
          settings: { ...settingsState.settings, reduceAnimations: true },
        });
      if (command === 'save_app_settings')
        return Promise.resolve({
          ...settingsState,
          settingsRevision: 1,
          settings: args?.settings ?? settingsState.settings,
        });
      if (command === 'get_panel_resize_edge') return Promise.resolve('bottom');
      if (command === 'get_panel_height_mode') return Promise.resolve('automatic');
      if (command === 'fit_panel_to_content') return Promise.resolve(true);
      return Promise.resolve();
    });
    try {
      render(App);
      await waitFor(() => expect(document.documentElement).toHaveAttribute('data-reduced-motion'));
      await screen.findByText('Plus');
      await openOptions();
      await chooseMenuItem('Settings');
      const toggle = screen.getByRole('checkbox', { name: 'Reduce Animations' });
      expect(toggle).toBeChecked();
      await fireEvent.click(toggle);
      await waitFor(() =>
        expect(mocks.invoke).toHaveBeenCalledWith(
          'save_app_settings',
          expect.objectContaining({
            settings: expect.objectContaining({ reduceAnimations: false }),
          }),
        ),
      );
      await waitFor(() =>
        expect(document.documentElement).not.toHaveAttribute('data-reduced-motion'),
      );
    } finally {
      window.matchMedia = originalMatchMedia;
    }
  });

  it('honors the system motion preference even when bootstrap settings fail', async () => {
    const originalMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockReturnValue({
      matches: true,
      media: '(prefers-reduced-motion: reduce)',
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    });
    mockInvoke((command: string) => {
      if (command === 'get_usage_state') return Promise.resolve(liveState);
      if (command === 'get_app_settings') return Promise.reject(new Error('settings unavailable'));
      return Promise.resolve();
    });
    try {
      render(App);
      await waitFor(() => expect(document.documentElement).toHaveAttribute('data-reduced-motion'));
    } finally {
      window.matchMedia = originalMatchMedia;
    }
  });

  it('suppresses the WebView context menu outside custom menu targets', async () => {
    render(App);
    await screen.findByText('Plus');
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true });
    screen.getByLabelText('OpenQuota usage dashboard').dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
  });

  it('keeps native persistence active through synthetic pointer handoff events', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      configurable: true,
      value: {},
    });
    try {
      render(App);
      const grip = await screen.findByRole('separator', { name: 'Resize panel height' });
      await waitFor(() => expect(grip).toHaveClass('panel-resize-dragger--bottom'));

      await fireEvent.pointerDown(grip, { button: 0 });
      expect(mocks.invoke).toHaveBeenCalledWith('begin_panel_resize');
      await waitFor(() => expect(mocks.startResizeDragging).toHaveBeenCalledWith('South'));
      await waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith('lock_panel_resize_axis'));
      expect(mocks.invoke).not.toHaveBeenCalledWith('finish_panel_resize');

      await fireEvent.pointerCancel(window);
      await fireEvent.pointerUp(window);
      expect(mocks.invoke).not.toHaveBeenCalledWith('finish_panel_resize');
    } finally {
      delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    }
  });

  it('changes panel height mode from Settings Appearance and keeps grip double-click available', async () => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      configurable: true,
      value: {},
    });
    const defaultInvoke = mocks.invoke.getMockImplementation()!;
    let persistedHeightMode: PanelHeightMode = 'manual';
    mocks.invoke.mockImplementation((command: string, args?: InvokeArgs) => {
      if (command === 'get_panel_height_mode') return Promise.resolve(persistedHeightMode);
      if (command === 'set_panel_height_automatic') {
        persistedHeightMode = 'automatic';
        return Promise.resolve();
      }
      if (command === 'set_panel_height_manual') {
        persistedHeightMode = 'manual';
        return Promise.resolve();
      }
      return defaultInvoke(command, args);
    });
    try {
      render(App);
      await screen.findByText('Plus');
      await openOptions();
      await chooseMenuItem('Settings');
      const windowMode = screen.getByRole('combobox', { name: 'Window Mode' });
      await selectOption(windowMode, 'Floating Window');
      await waitFor(() =>
        expect(mocks.invoke).toHaveBeenCalledWith(
          'save_app_settings',
          expect.objectContaining({
            settings: expect.objectContaining({ windowMode: 'floating' }),
          }),
        ),
      );

      const heightMode = screen.getByRole('combobox', { name: 'Panel Height' });
      await waitFor(() => expect(heightMode).toHaveDisplayValue('Manual'));

      await selectOption(heightMode, 'Automatic');
      expect(mocks.invoke).toHaveBeenCalledWith('set_panel_height_automatic');
      await waitFor(() => expect(heightMode).toHaveDisplayValue('Automatic'));

      await selectOption(heightMode, 'Manual');
      expect(mocks.invoke).toHaveBeenCalledWith('set_panel_height_manual');
      await waitFor(() => expect(heightMode).toHaveDisplayValue('Manual'));

      await fireEvent.click(screen.getByLabelText('Back'));
      const grip = screen.getByRole('separator', { name: 'Resize panel height' });
      await fireEvent.pointerDown(grip, { button: 0, detail: 1 });
      await fireEvent.pointerDown(grip, { button: 0, detail: 2 });
      await waitFor(() =>
        expect(
          mocks.invoke.mock.calls.filter(([command]) => command === 'set_panel_height_automatic'),
        ).toHaveLength(2),
      );
    } finally {
      delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    }
  });

  it('opens and dismisses the About panel from Options', async () => {
    render(App);
    await screen.findByText('Plus');
    const provider = screen.getByRole('group', { name: 'Codex provider' });
    await openOptions();
    provider.focus();
    await chooseMenuItem('About OpenQuota');
    expect(screen.getByRole('dialog', { name: 'About OpenQuota' })).toBeInTheDocument();
    const close = screen.getByRole('button', { name: 'Close About' });
    await waitFor(() => expect(close).toHaveFocus());
    expect(close.querySelector('svg')).not.toBeNull();
    expect(close).not.toHaveTextContent('×');
    await fireEvent.keyDown(close, { key: 'Tab' });
    expect(close).toHaveFocus();
    await fireEvent.keyDown(close, { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: 'About OpenQuota' })).not.toBeInTheDocument();
    await waitFor(() => expect(provider).toHaveFocus());
  });

  it('matches provider context-menu and Customize to Settings navigation behavior', async () => {
    render(App);
    await screen.findByText('Plus');
    await fireEvent.contextMenu(screen.getByRole('group', { name: 'Codex provider' }), {
      clientX: 120,
      clientY: 180,
    });
    expect(menuLabels()).toContain('Share Screenshot');
    await chooseMenuItem('Customize…');
    expect(screen.getByRole('heading', { name: 'Codex' })).toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
    expect(screen.getByRole('heading', { name: 'Settings' })).toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: 'Customize' }));
    expect(screen.getByRole('heading', { name: 'Customize' })).toBeInTheDocument();
  });

  it('opens dashboard context menus as system menus where the pointer is', async () => {
    render(App);
    await screen.findByText('Plus');
    await fireEvent.contextMenu(screen.getByRole('group', { name: 'Codex provider' }), {
      clientX: 120,
      clientY: 180,
    });
    expect(openMenu()!.at).toEqual({ x: 120, y: 180 });
    const provider = menuLabels();
    expect(provider.slice(0, 3)).toEqual(['Hide Codex', '-', 'Refresh Codex']);
    expect(provider.slice(-3)).toEqual(['Customize…', '-', 'Share Screenshot']);

    await fireEvent.contextMenu(screen.getByRole('group', { name: 'Session options' }), {
      clientX: 140,
      clientY: 220,
    });
    expect(openMenu()!.at).toEqual({ x: 140, y: 220 });
    expect(menuLabels()).toEqual([
      'Hide',
      expect.stringMatching(/^(Unstar|Star for menu bar)$/),
      '-',
      'Refresh Codex',
      'Customize…',
    ]);
  });

  it('hides a dashboard metric without removing its menu bar star', async () => {
    render(App);
    await screen.findByText('Plus');
    await fireEvent.contextMenu(screen.getByRole('group', { name: 'Session options' }), {
      clientX: 120,
      clientY: 180,
    });
    await chooseMenuItem('Hide');

    await waitFor(() => {
      const save = [...mocks.invoke.mock.calls]
        .reverse()
        .find((call: unknown[]) => call[0] === 'save_app_settings');
      const settings = save?.[1]?.settings as AppSettings | undefined;
      const session = settings?.providers
        .find((provider) => provider.id === 'codex')
        ?.metrics.find((metric) => metric.id === 'codex.session');
      expect(session).toMatchObject({ enabled: false, pinned: true });
    });
  });

  it('toggles strictActiveConfiguration with Alt+Cmd+/ (including macOS Option+Slash key)', async () => {
    render(App);
    await waitFor(() => expect(screen.getByRole('heading', { name: 'Codex' })).toBeInTheDocument());

    await fireEvent.keyDown(document, {
      key: '÷',
      code: 'Slash',
      altKey: true,
      metaKey: true,
    });

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ strictActiveConfiguration: false }),
        }),
      ),
    );

    await fireEvent.keyDown(document, {
      key: '/',
      code: 'Slash',
      altKey: true,
      metaKey: true,
    });

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(
        'save_app_settings',
        expect.objectContaining({
          settings: expect.objectContaining({ strictActiveConfiguration: true }),
        }),
      ),
    );
  });
});
