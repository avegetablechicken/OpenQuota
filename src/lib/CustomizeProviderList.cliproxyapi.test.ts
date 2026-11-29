import { cleanup, render, screen, within } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { chooseMenuItem, menuLabels, openMenu } from '../test/nativeMenu';
import CustomizeProviderList from './CustomizeProviderList.svelte';
import { cliProxyApiProviderId, rememberCliProxyApiAddress } from './cliProxyApi';
import { ProviderCatalogIndex } from './metrics';
import type { AppSettings, ProviderCatalog, ProviderLayout } from './types';

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }));

const upstreams = ['codex', 'claude', 'antigravity', 'grok'] as const;
const labels = { codex: 'Codex', claude: 'Claude', antigravity: 'Antigravity', grok: 'Grok' };
const cards = [1, 2].flatMap((server) =>
  upstreams.map((upstream) => ({
    id: cliProxyApiProviderId(server, upstream),
    name: `${server === 1 ? 'CLIProxyAPI' : `CLIProxyAPI ${server}`} · ${labels[upstream]}`,
  })),
);

const catalog: ProviderCatalog = {
  providers: [
    ...cards.map(({ id, name }) => ({
      id,
      displayName: name,
      shortName: 'CP',
      fallbackEnabled: false,
      localUsageSourceNote: null,
      links: [],
      metrics: [],
    })),
    {
      id: 'sub2api',
      displayName: 'Sub2API',
      shortName: 'S2',
      fallbackEnabled: false,
      localUsageSourceNote: null,
      links: [],
      metrics: [],
    },
  ],
  connectionConfigProviderIds: ['sub2api', ...cards.map(({ id }) => id)],
};

function layout(id: string, configured: boolean): ProviderLayout {
  return { id, enabled: configured, detected: configured, expanded: false, metrics: [] };
}

function settings(providers: ProviderLayout[]): AppSettings {
  return {
    schemaVersion: 7,
    providerNames: {},
    knownProviderIds: providers.map((provider) => provider.id),
    providers,
    showTotalSpend: false,
    theme: 'system',
    density: 'default',
    reduceAnimations: false,
    windowMode: 'popup',
    menuBarStyle: 'icon',
    usageDisplay: 'used',
    updateFrequency: 'adaptive',
    resetDisplay: 'countdown',
    timeFormat: 'system',
    alwaysShowPacing: false,
    launchAtLogin: false,
    autoCheckUpdates: true,
    dismissedUpdateVersion: null,
    lastUpdateCheckAt: null,
    globalShortcut: null,
    logLevel: 'info',
    notifications: {
      almostOut: false,
      cuttingItClose: false,
      willRunOut: false,
      fullyUsed: false,
      usageReset: false,
    },
    totalSpendMetric: 'tokens',
    totalSpendPeriod: 'last30Days',
    detectionNoticeDismissed: true,
  } as AppSettings;
}

function renderList(
  providers: ProviderLayout[],
  onOpenServer = vi.fn(),
  onChange = vi.fn(),
  onOpen = vi.fn(),
) {
  render(CustomizeProviderList, {
    settings: settings(providers),
    catalog: new ProviderCatalogIndex(catalog),
    metricPolicies: {},
    onOpen,
    onOpenServer,
    onChange,
    onReorderStart: vi.fn(),
    onReorderEnd: vi.fn(),
    onSettings: vi.fn(),
    reducedMotion: false,
  });
}

describe('CustomizeProviderList CLIProxyAPI servers', () => {
  beforeEach(() => {
    mocks.invoke.mockReset();
    mocks.invoke.mockImplementation(async (command: string) =>
      command === 'get_cliproxyapi_config_state'
        ? { configured: true, address: 'http://127.0.0.1:8317' }
        : { configured: false, baseUrl: '', email: '', upstream: 'codex' },
    );
  });

  afterEach(() => {
    cleanup();
    rememberCliProxyApiAddress('cliproxyapi@codex', '');
  });

  it('lists a saved server once, bound to no upstream', async () => {
    const onOpenServer = vi.fn();
    const onChange = vi.fn();
    const onOpen = vi.fn();
    renderList(
      [layout('sub2api', false), ...cards.map(({ id }) => layout(id, !id.endsWith('-2')))],
      onOpenServer,
      onChange,
      onOpen,
    );

    const selfHostable = await screen.findByRole('group', { name: 'Self-hostable providers' });
    expect(await within(selfHostable).findByText('127.0.0.1:8317')).toBeInTheDocument();
    expect(within(selfHostable).getByText('CLIProxyAPI')).toBeInTheDocument();
    expect(screen.queryByText(/CLIProxyAPI ·/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Codex|Claude|Antigravity|Grok/)).not.toBeInTheDocument();
    expect(mocks.invoke).toHaveBeenCalledWith('get_cliproxyapi_config_state', {
      providerId: 'cliproxyapi@codex',
    });
    expect(mocks.invoke).not.toHaveBeenCalledWith('get_sub2api_config_state', {
      providerId: expect.stringMatching(/^cliproxyapi/),
    });

    within(selfHostable).getByRole('button', { name: 'Customize CLIProxyAPI' }).click();
    expect(onOpenServer).toHaveBeenCalledWith(1);
    expect(onOpen).not.toHaveBeenCalled();

    // One switch shows or hides every upstream's card of the server.
    within(selfHostable).getByRole('checkbox', { name: 'Show CLIProxyAPI' }).click();
    const saved = onChange.mock.calls[0][0] as AppSettings;
    expect(
      saved.providers
        .filter((provider) => /^cliproxyapi@\w+$/.test(provider.id))
        .map((provider) => provider.enabled),
    ).toEqual([false, false, false, false]);

    // The server row moves like any other row.
    expect(
      within(selfHostable).getByRole('button', { name: 'Move CLIProxyAPI' }),
    ).toBeInTheDocument();

    // One Add row asks which kind to add when both can be.
    expect(within(selfHostable).getAllByText(/^Add /)).toHaveLength(1);
    within(selfHostable).getByText('Add Account').click();
    expect(menuLabels(openMenu()?.entries)).toEqual(['Sub2API', 'CLIProxyAPI']);
    await chooseMenuItem('CLIProxyAPI');
    expect(onOpenServer).toHaveBeenLastCalledWith(2);
  });

  it('adds a server by opening its screen without enabling any card', async () => {
    const onOpenServer = vi.fn();
    const onChange = vi.fn();
    renderList(
      [layout('sub2api', true), ...cards.map(({ id }) => layout(id, false))],
      onOpenServer,
      onChange,
    );

    // Only a server can be added, so Add opens its screen at once.
    (await screen.findByText('Add Account')).click();
    expect(openMenu()).toBeNull();
    expect(onOpenServer).toHaveBeenCalledWith(1);
    expect(onChange).not.toHaveBeenCalled();
  });
});
