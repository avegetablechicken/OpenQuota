import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { chooseMenuItem, menuLabels } from '../test/nativeMenu';
import { codexState, providerCatalog, settingsState } from '../test/appFixtures';
import Dashboard from './Dashboard.svelte';
import { ProviderCatalogIndex } from './metrics';
import type {
  AppSettings,
  ProviderCatalog,
  ProviderLayout,
  ProviderSnapshot,
  ProviderViewState,
} from './types';

afterEach(cleanup);

const weekly = providerCatalog.providers
  .find((provider) => provider.id === 'codex')!
  .metrics.find((metric) => metric.id === 'codex.weekly')!;

function upstreamCard(id: string, displayName: string) {
  return {
    id,
    displayName,
    shortName: 'CPA',
    fallbackEnabled: false,
    localUsageSourceNote: null,
    links: [],
    metrics: [{ ...weekly, id: `${id}.weekly` }],
  };
}

const catalog: ProviderCatalog = {
  ...providerCatalog,
  connectionConfigProviderIds: ['cliproxyapi@codex', 'cliproxyapi@claude', 'cliproxyapi@grok'],
  providers: [
    ...providerCatalog.providers,
    upstreamCard('cliproxyapi@codex', 'CLIProxyAPI · Codex'),
    upstreamCard('cliproxyapi@claude', 'CLIProxyAPI · Claude'),
    upstreamCard('cliproxyapi@grok', 'CLIProxyAPI · Grok'),
  ],
};

function layout(id: string, detected = true): ProviderLayout {
  return {
    id,
    enabled: true,
    detected,
    expanded: false,
    metrics: [{ id: `${id}.weekly`, enabled: true, section: 'alwaysVisible', pinned: false }],
  };
}

function accounts(id: string, names: string[]): ProviderViewState {
  const base = codexState.snapshot!;
  const weekly = { ...base.quotas[1], usedPercent: 40 };
  const snapshot = (plan: string): ProviderSnapshot => ({
    ...structuredClone(base),
    providerId: id,
    plan,
    quotas: [weekly],
    valueMetrics: [],
    usageHistories: {},
  });
  return {
    ...structuredClone(codexState),
    snapshot: {
      ...snapshot(''),
      accounts: names.map((name, index) => ({
        id: String(index + 1),
        name: `CLIProxyAPI · ${id === 'cliproxyapi@codex' ? 'Codex' : 'Claude'} · ${name}`,
        snapshot: snapshot(index === 0 ? 'Pro' : 'Plus'),
      })),
    },
  };
}

function dashboard(
  providers: Record<string, ProviderViewState>,
  order: ProviderLayout[],
  {
    names = {},
    renamable = [],
    providerLinks = {},
  }: {
    names?: Record<string, string>;
    renamable?: string[];
    providerLinks?: Record<string, { label: string; url: string }[]>;
  } = {},
) {
  const settings: AppSettings = {
    ...structuredClone(settingsState.settings),
    providers: order,
    providerNames: names,
  };
  settings.showTotalSpend = false;
  const props = {
    settings,
    catalog: new ProviderCatalogIndex(catalog),
    now: Date.parse('2026-07-10T11:00:00Z'),
    renamableProviderIds: renamable,
    metricPolicies: {},
    providerLinks,
    reducedMotion: true,
    viewState: { providers },
    updateStatus: null,
    installingUpdate: false,
    updateProgress: null,
    updateError: null,
    onSettingsChange: vi.fn(),
    onCustomizationChange: vi.fn(),
    onReorderStart: vi.fn(),
    onReorderEnd: vi.fn(),
    onCustomize: vi.fn(),
    onOpenProviderCustomize: vi.fn(),
    onOpenServerCustomize: vi.fn(),
    onRenameProvider: vi.fn(),
    onShare: vi.fn(),
    onShareTotal: vi.fn(),
    onRefresh: vi.fn(),
    onOpenProviderLink: vi.fn(),
    onContentMorph: vi.fn(),
    onInstallUpdate: vi.fn(),
    onOpenUpdatePage: vi.fn(),
  };
  return { props, ...render(Dashboard, props) };
}

const order = () => [
  layout('cliproxyapi@claude'),
  { ...structuredClone(settingsState.settings.providers[0]) },
  layout('cliproxyapi@codex'),
  layout('cliproxyapi@grok', false),
];
const servers = () => ({
  codex: structuredClone(codexState),
  'cliproxyapi@codex': accounts('cliproxyapi@codex', ['a@example.com', 'b@example.com']),
  'cliproxyapi@claude': accounts('cliproxyapi@claude', ['c@example.com']),
});

it('shows every upstream of a server on one card, in upstream order, where its first card is', () => {
  const { container } = dashboard(servers(), order());
  const sections = [...container.querySelectorAll<HTMLElement>('.provider-section')];
  expect(sections.map((section) => section.dataset.providerId)).toEqual(['cliproxyapi:1', 'codex']);
  const card = screen.getByRole('group', { name: 'CLIProxyAPI provider' });
  expect(within(card).getByRole('heading', { level: 1 })).toHaveTextContent('CLIProxyAPI');
  const names = [...card.querySelectorAll('.upstream-account-name')].map((name) =>
    name.textContent?.trim(),
  );
  expect(names).toEqual(['a@example.com', 'b@example.com', 'c@example.com']);
  const marks = [...card.querySelectorAll('.upstream-account-mark')].map((mark) =>
    mark.textContent?.trim(),
  );
  expect(marks).toEqual(['Codex', 'Codex', 'Claude']);
  expect(card.querySelectorAll('.upstream-account--compact')).toHaveLength(3);
});

it('shows one account of a server under its upstream mark', () => {
  const providers = servers();
  delete (providers as Partial<typeof providers>)['cliproxyapi@codex'];
  const { container } = dashboard(providers, order());
  const card = screen.getByRole('group', { name: 'CLIProxyAPI provider' });
  expect(card.querySelector('.upstream-account-mark')).toHaveTextContent('Claude');
  expect(card.querySelector('.provider-header .plan')).not.toBeInTheDocument();
  expect(container.querySelector('[data-account-provider="cliproxyapi@claude"]')).toHaveAttribute(
    'data-account-id',
    '1',
  );
});

it('names the upstream of an error and configures its server', async () => {
  const providers = servers();
  providers['cliproxyapi@claude'] = {
    ...providers['cliproxyapi@claude'],
    error: 'The management key was refused',
    errorKind: 'authentication',
  };
  const { props } = dashboard(providers, order());
  expect(screen.getByRole('alert')).toHaveTextContent('Claude: The management key was refused');
  const card = screen.getByRole('group', { name: 'CLIProxyAPI provider' });
  await fireEvent.click(within(card).getByRole('button', { name: /^Configure / }));
  expect(props.onOpenServerCustomize).toHaveBeenCalledWith(1);
  expect(props.onOpenProviderCustomize).not.toHaveBeenCalled();
});

it('hides, refreshes and customizes a server from its card', async () => {
  const { props } = dashboard(servers(), order());
  const card = screen.getByRole('group', { name: 'CLIProxyAPI provider' });
  await fireEvent.contextMenu(card.querySelector('.provider-header')!);
  expect(menuLabels()).toEqual(['Hide CLIProxyAPI', '-', 'Refresh CLIProxyAPI', 'Customize…']);
  await chooseMenuItem('Refresh CLIProxyAPI');
  expect(props.onRefresh.mock.calls.map(([id]) => id).sort()).toEqual([
    'cliproxyapi@claude',
    'cliproxyapi@codex',
  ]);
  await fireEvent.contextMenu(card.querySelector('.provider-header')!);
  await chooseMenuItem('Customize…');
  expect(props.onOpenServerCustomize).toHaveBeenCalledWith(1);
  await fireEvent.contextMenu(card.querySelector('.provider-header')!);
  await chooseMenuItem('Hide CLIProxyAPI');
  const hidden: AppSettings = props.onCustomizationChange.mock.calls[0][0];
  expect(
    hidden.providers.filter((provider) => !provider.enabled).map((provider) => provider.id),
  ).toEqual(['cliproxyapi@claude', 'cliproxyapi@codex', 'cliproxyapi@grok']);
});

it('moves a server card with all its upstreams', async () => {
  const { props } = dashboard(servers(), order());
  await fireEvent.keyDown(screen.getByRole('button', { name: 'Move CLIProxyAPI' }), {
    key: 'ArrowDown',
    altKey: true,
  });
  const moved: AppSettings = props.onCustomizationChange.mock.calls[0][0];
  expect(moved.providers.map((provider) => provider.id)).toEqual([
    'codex',
    'cliproxyapi@claude',
    'cliproxyapi@codex',
    'cliproxyapi@grok',
  ]);
});

it('shows the server name and renames the server from its card or an account', async () => {
  const { props } = dashboard(servers(), order(), {
    names: { 'cliproxyapi@codex': 'Home' },
    renamable: ['cliproxyapi@codex', 'cliproxyapi@claude'],
  });
  const card = screen.getByRole('group', { name: 'Home provider' });
  expect(within(card).getByRole('heading', { level: 1 })).toHaveTextContent('Home');
  await fireEvent.contextMenu(card.querySelector('.provider-header')!);
  expect(menuLabels()).toEqual(['Hide Home', '-', 'Refresh Home', 'Rename…', 'Customize…']);
  await chooseMenuItem('Rename…');
  expect(props.onRenameProvider).toHaveBeenLastCalledWith('cliproxyapi@codex');
  await fireEvent.contextMenu(card.querySelector('[data-account-provider="cliproxyapi@claude"]')!);
  expect(menuLabels()[0]).toBe('Hide Home · Claude');
  await chooseMenuItem('Rename…');
  expect(props.onRenameProvider).toHaveBeenLastCalledWith('cliproxyapi@codex');
});

it('shows the server Dashboard link once per card instead of once per account', async () => {
  const { props } = dashboard(servers(), order(), {
    providerLinks: {
      'cliproxyapi@codex': [
        { label: 'Dashboard', url: 'http://127.0.0.1:8317/management.html' },
      ],
      'cliproxyapi@claude': [
        { label: 'Dashboard', url: 'http://127.0.0.1:8317/management.html' },
      ],
    },
  });
  const card = screen.getByRole('group', { name: 'CLIProxyAPI provider' });
  expect(within(card).queryAllByRole('button', { name: 'Show more' })).toHaveLength(1);
  await fireEvent.click(within(card).getByRole('button', { name: 'Show more' }));
  const linkButtons = within(card).getAllByRole('button', {
    name: 'Dashboard, opens in browser',
  });
  expect(linkButtons).toHaveLength(1);
  await fireEvent.click(linkButtons[0]);
  expect(props.onOpenProviderLink).toHaveBeenCalledWith('cliproxyapi@codex', 0);
});
