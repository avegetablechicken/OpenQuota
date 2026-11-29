import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { settingsState } from '../test/appFixtures';
import MetricRenderer from './MetricRenderer.svelte';
import { ProviderCatalogIndex } from './metrics';
import type { MetricDefinition, ProviderSnapshot } from './types';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

afterEach(() => cleanup());

function renderResets(providerId: string, accountId?: string) {
  const definition: MetricDefinition = {
    id: `${providerId}.resets`,
    label: 'Rate Limit Resets',
    source: { kind: 'value', sourceId: 'sub2apiRateLimitResets' },
    pinnable: true,
    defaultEnabled: true,
    defaultSection: 'onDemand',
    defaultPinned: false,
    tray: { shortLabel: 'R', suffix: 'resets' },
  };
  const catalog = new ProviderCatalogIndex({
    providers: [
      {
        id: providerId,
        displayName: providerId,
        shortName: 'S2',
        fallbackEnabled: false,
        localUsageSourceNote: null,
        links: [],
        metrics: [definition],
      },
    ],
    connectionConfigProviderIds: [providerId],
  });
  const snapshot: ProviderSnapshot = {
    providerId,
    upstreamProviderId: 'codex',
    plan: null,
    quotas: [],
    valueMetrics: [
      {
        id: 'sub2apiRateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 2, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-03-10T16:00:00Z', '2026-03-20T16:00:00Z'],
      },
    ],
    statusMetrics: [],
    notices: [],
    warnings: [],
    usageHistories: {},
    refreshedAt: '2026-02-20T16:00:00Z',
  };
  render(MetricRenderer, {
    layout: { id: definition.id, enabled: true, section: 'onDemand', pinned: false },
    snapshot,
    settings: structuredClone(settingsState.settings),
    now: Date.parse(snapshot.refreshedAt),
    catalog,
    viewMode: 'all',
    accountId,
    onSettingsChange: vi.fn(),
  });
}

/** Which of the two resets, earliest first, offer Use. */
async function useButtons() {
  await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' }));
  return [...document.querySelectorAll('.reset-entry')].map(
    (entry) => entry.querySelector('.reset-use') !== null,
  );
}

it('offers a Sub2API account only the Codex reset its server would consume', async () => {
  renderResets('sub2api@2', '1');
  expect(await useButtons()).toEqual([true, false]);
});

it('offers a CLIProxyAPI account every Codex reset, since its claim names the credit', async () => {
  renderResets('cliproxyapi@codex', 'abc');
  expect(await useButtons()).toEqual([true, true]);
});

it('offers no reset when the row names no upstream account', async () => {
  renderResets('sub2api');
  expect(await useButtons()).toEqual([false, false]);
});
