import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import CliProxyApiServerDetail from './CliProxyApiServerDetail.svelte';
import { cliProxyApiProviderId } from './cliProxyApi';
import { sub2ApiSnapshotContext } from './sub2ApiUpstreams';
import { providerCatalogIndex } from '../test/appFixtures';
import type { AppSettings, ProviderLayout, ProviderSnapshot } from './types';

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }));

const upstreams = ['codex', 'claude', 'antigravity', 'grok'] as const;

function layout(id: string): ProviderLayout {
  return { id, enabled: true, detected: true, expanded: false, metrics: [] };
}

function snapshot(accounts: number): ProviderSnapshot {
  return {
    providerId: 'x',
    plan: null,
    quotas: [],
    valueMetrics: [],
    statusMetrics: [],
    notices: [],
    usageHistories: {} as ProviderSnapshot['usageHistories'],
    warnings: [],
    refreshedAt: '2026-11-29T00:00:00Z',
    accounts: Array.from({ length: accounts }, (_, index) => ({
      id: `${index}`,
      name: `${index}`,
      snapshot: {} as ProviderSnapshot,
    })),
  };
}

const settings = {
  providerNames: {},
  providerProxies: {},
  providers: upstreams.map((upstream) => layout(cliProxyApiProviderId(1, upstream))),
} as unknown as AppSettings;

describe('CliProxyApiServerDetail', () => {
  beforeEach(() => {
    mocks.invoke.mockReset();
    mocks.invoke.mockResolvedValue({ configured: true, address: 'http://127.0.0.1:8317' });
  });

  afterEach(cleanup);

  it('lists the server upstreams and opens or hides each card', async () => {
    const onOpen = vi.fn();
    const onChange = vi.fn();
    const snapshots: Record<string, ProviderSnapshot> = {
      'cliproxyapi@codex': snapshot(2),
      'cliproxyapi@claude': snapshot(0),
    };
    render(CliProxyApiServerDetail, {
      props: {
        settings,
        catalog: providerCatalogIndex,
        renamableProviderIds: [],
        server: 1,
        onOpen,
        onChange,
        onNameChange: vi.fn(),
        reducedMotion: true,
      },
      context: new Map([[sub2ApiSnapshotContext, (id: string) => snapshots[id]]]),
    });

    const list = screen.getByRole('group', { name: 'Upstreams' });
    expect(within(list).getByText('2 credentials')).toBeInTheDocument();
    expect(within(list).getByText('No enabled credentials')).toBeInTheDocument();
    expect(within(list).getAllByText('Not refreshed yet')).toHaveLength(2);
    expect(await screen.findByText('127.0.0.1:8317')).toBeInTheDocument();

    within(list).getByRole('button', { name: 'Customize Claude' }).click();
    expect(onOpen).toHaveBeenCalledWith('cliproxyapi@claude');

    within(list).getByRole('checkbox', { name: 'Show Grok' }).click();
    const saved = onChange.mock.calls[0][0] as AppSettings;
    expect(saved.providers.map((provider) => provider.enabled)).toEqual([true, true, true, false]);
    expect(mocks.invoke).toHaveBeenCalledWith('get_cliproxyapi_config_state', {
      providerId: 'cliproxyapi@codex',
    });
    expect(screen.queryByRole('textbox', { name: /^Name for / })).not.toBeInTheDocument();
  });

  it('names the server once, under its first card', async () => {
    const onNameChange = vi.fn();
    render(CliProxyApiServerDetail, {
      props: {
        settings: {
          ...settings,
          providerNames: { 'cliproxyapi@codex-2': 'Office' },
          providers: upstreams.map((upstream) => layout(cliProxyApiProviderId(2, upstream))),
        },
        catalog: providerCatalogIndex,
        renamableProviderIds: upstreams.map((upstream) => cliProxyApiProviderId(2, upstream)),
        server: 2,
        onOpen: vi.fn(),
        onChange: vi.fn(),
        onNameChange,
        reducedMotion: true,
      },
    });

    expect(screen.getByRole('region', { name: 'Customize Office' })).toBeInTheDocument();
    const name = screen.getByRole('textbox', { name: 'Name for CLIProxyAPI 2' });
    expect(name).toHaveValue('Office');
    expect(
      within(screen.getByRole('region', { name: 'Server' })).getByText('Office'),
    ).toBeVisible();
    await fireEvent.input(name, { target: { value: 'Home' } });
    await fireEvent.blur(name);
    const saved = onNameChange.mock.calls[0][0] as AppSettings;
    expect(saved.providerNames).toEqual({ 'cliproxyapi@codex-2': 'Home' });
  });
});
