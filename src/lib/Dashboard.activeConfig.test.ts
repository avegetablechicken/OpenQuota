import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { providerCatalog, settingsState } from '../test/appFixtures';
import Dashboard from './Dashboard.svelte';
import { ProviderCatalogIndex } from './metrics';
import SettingsScreen from './SettingsScreen.svelte';
import type { AppSettings, ProviderLayout, ProviderSnapshot } from './types';

afterEach(() => cleanup());

function snapshot(providerId: string): ProviderSnapshot {
  return {
    providerId,
    plan: 'Pro',
    quotas: [
      {
        id: 'session',
        label: 'Session',
        usedPercent: 25,
        resetsAt: null,
        periodSeconds: 18000,
        format: 'percent',
        usedValue: null,
        limitValue: null,
        estimated: false,
      },
    ],
    valueMetrics: [],
    statusMetrics: [],
    notices: [],
    usageHistories: {},
    warnings: [],
    refreshedAt: '2026-12-03T00:00:00.000Z',
  };
}

function buildDashboardProps(
  strictActiveConfiguration: boolean | undefined,
  inactiveProviderIds: string[],
  activeProviderUpstreams: Record<string, string> = {},
  disabledProviderIds: string[] = [],
  reducedMotion = true,
) {
  const catalog = new ProviderCatalogIndex({
    ...providerCatalog,
    providers: [
      ...providerCatalog.providers,
      {
        id: 'sub2api',
        displayName: 'Sub2API',
        shortName: 'S2',
        fallbackEnabled: false,
        localUsageSourceNote: null,
        links: [],
        metrics: [
          {
            id: 'sub2api.session',
            label: 'Session',
            source: { kind: 'quota', sourceId: 'session', sessionWindow: true },
            pinnable: true,
            defaultEnabled: true,
            defaultSection: 'alwaysVisible',
            defaultPinned: true,
            tray: { shortLabel: 'S', suffix: null },
          },
        ],
      },
    ],
    connectionConfigProviderIds: ['sub2api'],
  });
  const settings: AppSettings = {
    ...structuredClone(settingsState.settings),
    showTotalSpend: false,
    strictActiveConfiguration,
    providers: (
      [
        {
          id: 'codex',
          enabled: true,
          detected: true,
          expanded: false,
          metrics: [{ id: 'codex.session', enabled: true, section: 'alwaysVisible', pinned: true }],
        },
        {
          id: 'claude',
          enabled: true,
          detected: true,
          expanded: false,
          metrics: [
            { id: 'claude.session', enabled: true, section: 'alwaysVisible', pinned: true },
          ],
        },
        {
          id: 'sub2api',
          enabled: true,
          detected: true,
          expanded: false,
          metrics: [
            { id: 'sub2api.session', enabled: true, section: 'alwaysVisible', pinned: true },
          ],
        },
      ] satisfies ProviderLayout[]
    ).map((provider) => ({ ...provider, enabled: !disabledProviderIds.includes(provider.id) })),
  };

  return {
    viewState: {
      inactiveProviderIds,
      activeProviderUpstreams,
      providers: {
        codex: {
          snapshot: snapshot('codex'),
          source: 'live' as const,
          refreshing: false,
          stale: false,
          error: null,
          errorKind: null,
          lastAttemptAt: '2026-12-03T00:00:00.000Z',
        },
        sub2api: {
          snapshot: snapshot('sub2api'),
          source: 'live' as const,
          refreshing: false,
          stale: false,
          error: null,
          errorKind: null,
          lastAttemptAt: '2026-12-03T00:00:00.000Z',
        },
        claude: {
          snapshot: snapshot('claude'),
          source: 'live' as const,
          refreshing: false,
          stale: false,
          error: null,
          errorKind: null,
          lastAttemptAt: '2026-12-03T00:00:00.000Z',
        },
      },
    },
    settings,
    now: Date.parse('2026-12-03T00:05:00.000Z'),
    catalog,
    renamableProviderIds: [],
    metricPolicies: {},
    onSettingsChange: vi.fn(),
    onCustomizationChange: vi.fn(),
    onReorderStart: vi.fn(),
    onReorderEnd: vi.fn(),
    onCustomize: vi.fn(),
    onOpenProviderCustomize: vi.fn(),
    onRenameProvider: vi.fn(),
    onShare: vi.fn(),
    onShareTotal: vi.fn(),
    onRefresh: vi.fn(),
    onOpenProviderLink: vi.fn(),
    onContentMorph: vi.fn(),
    reducedMotion,
    updateStatus: null,
    installingUpdate: false,
    updateProgress: null,
    updateError: null,
    onInstallUpdate: vi.fn(),
    onOpenUpdatePage: vi.fn(),
  };
}

function renderDashboard(
  strictActiveConfiguration: boolean | undefined,
  inactiveProviderIds: string[],
  activeProviderUpstreams: Record<string, string> = {},
  disabledProviderIds: string[] = [],
) {
  return render(
    Dashboard,
    buildDashboardProps(
      strictActiveConfiguration,
      inactiveProviderIds,
      activeProviderUpstreams,
      disabledProviderIds,
    ),
  );
}

it('hides inactive providers and places active unofficial cards in their official provider slot', () => {
  renderDashboard(true, ['codex'], { sub2api: 'codex' });

  expect(screen.queryByRole('heading', { name: 'Codex' })).not.toBeInTheDocument();
  const headings = screen.getAllByRole('heading', { level: 1 }).map((el) => el.textContent);
  expect(headings).toEqual(['Sub2API', 'Claude']);
});

it('keeps an active unofficial card in its own place when its official provider is disabled', () => {
  renderDashboard(true, ['codex'], { sub2api: 'codex' }, ['codex']);

  const headings = screen.getAllByRole('heading', { level: 1 }).map((el) => el.textContent);
  expect(headings).toEqual(['Claude', 'Sub2API']);
});

it('shows all enabled providers in raw layout order when strict active configuration is disabled', () => {
  renderDashboard(false, ['codex'], { sub2api: 'codex' });

  const headings = screen.getAllByRole('heading', { level: 1 }).map((el) => el.textContent);
  expect(headings).toEqual(['Codex', 'Claude', 'Sub2API']);
});

it('exposes the strict active configuration toggle in SettingsScreen enabled by default', async () => {
  const onChange = vi.fn();
  render(SettingsScreen, {
    settingsView: structuredClone(settingsState),
    platform: 'macos',
    panelHeightMode: 'automatic',
    onChange,
    onPanelHeightModeChange: vi.fn(),
    onRequestNotifications: vi.fn(),
    onOpenNotificationSettings: vi.fn(),
    updateError: null,
    checkingUpdate: false,
    onCheckForUpdates: vi.fn(),
    onCustomize: vi.fn(),
    onCopyLogPath: vi.fn().mockResolvedValue(undefined),
    onOpenLogFolder: vi.fn().mockResolvedValue(undefined),
    onResetAllSettings: vi.fn(),
  });

  const checkbox = screen.getByRole('checkbox', { name: /Only Show Active Configuration/i });
  expect(checkbox).toBeChecked();

  await fireEvent.click(checkbox);
  expect(onChange).toHaveBeenCalledWith(
    expect.objectContaining({ strictActiveConfiguration: false }),
  );
});

it('slides hidden cards in place without flip-animating across different cards when toggling strict active configuration', async () => {
  const props = buildDashboardProps(true, ['codex'], { sub2api: 'codex' }, [], false);
  const { rerender, container } = render(Dashboard, props);

  const shells = () => [...container.querySelectorAll<HTMLElement>('.provider-reorder-shell')];
  const rectSpy = vi
    .spyOn(HTMLElement.prototype, 'getBoundingClientRect')
    .mockImplementation(function (this: HTMLElement) {
      const index = shells().indexOf(this);
      const top = index >= 0 ? index * 120 : 0;
      return new DOMRect(0, top, 300, 100);
    });
  const animatedElements: Element[] = [];
  const originalAnimate = Element.prototype.animate;
  const animateSpy = vi.spyOn(Element.prototype, 'animate').mockImplementation(function (
    this: Element,
    ...args
  ) {
    animatedElements.push(this);
    return originalAnimate.apply(this, args);
  });

  try {
    await rerender({
      ...props,
      settings: { ...props.settings, strictActiveConfiguration: false },
    });

    expect(screen.getAllByRole('heading', { level: 1 }).map((el) => el.textContent)).toEqual([
      'Codex',
      'Claude',
      'Sub2API',
    ]);
    expect(animatedElements.some((el) => el.classList.contains('provider-morph-slot'))).toBe(true);
    expect(animatedElements.some((el) => el.classList.contains('provider-reorder-shell'))).toBe(
      false,
    );

    animatedElements.length = 0;

    await rerender({
      ...props,
      settings: { ...props.settings, strictActiveConfiguration: true },
    });

    expect(animatedElements.some((el) => el.classList.contains('provider-morph-slot'))).toBe(true);
    expect(animatedElements.some((el) => el.classList.contains('provider-reorder-shell'))).toBe(
      false,
    );
  } finally {
    rectSpy.mockRestore();
    animateSpy.mockRestore();
  }
});

it('still flip-animates cards when the user explicitly reorders them', async () => {
  const props = buildDashboardProps(false, [], {}, [], false);
  const rerenderRef: { current?: (nextProps: typeof props) => Promise<void> } = {};
  props.onCustomizationChange = vi.fn((next: AppSettings) => {
    void rerenderRef.current?.({ ...props, settings: next });
  });
  const { rerender, container } = render(Dashboard, props);
  rerenderRef.current = rerender;

  const shells = () => [...container.querySelectorAll<HTMLElement>('.provider-reorder-shell')];
  const rectSpy = vi
    .spyOn(HTMLElement.prototype, 'getBoundingClientRect')
    .mockImplementation(function (this: HTMLElement) {
      const index = shells().indexOf(this);
      const top = index >= 0 ? index * 120 : 0;
      return new DOMRect(0, top, 300, 100);
    });
  const animateSpy = vi.spyOn(Element.prototype, 'animate');

  try {
    const moveCodex = screen.getByRole('button', { name: 'Move Codex' });
    await fireEvent.keyDown(moveCodex, { key: 'ArrowDown', altKey: true });

    expect(screen.getAllByRole('heading', { level: 1 }).map((el) => el.textContent)).toEqual([
      'Claude',
      'Codex',
      'Sub2API',
    ]);
    expect(animateSpy).toHaveBeenCalled();
  } finally {
    rectSpy.mockRestore();
    animateSpy.mockRestore();
  }
});
