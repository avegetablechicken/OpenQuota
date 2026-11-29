import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { settingsState } from '../test/appFixtures';
import MetricRenderer from './MetricRenderer.svelte';
import { ProviderCatalogIndex } from './metrics';
import type { MetricDefinition, ProviderSnapshot } from './types';

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }));

afterEach(() => cleanup());

function renderResets(providerId: string, upstream: 'codex' | 'claude') {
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
    upstreamProviderId: upstream,
    plan: null,
    quotas: [],
    valueMetrics: [
      {
        id: 'sub2apiRateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 2, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-03-10T16:00:00Z', '2026-03-20T16:00:00Z'],
        resetCredits: [
          { expiresAt: '2026-03-10T16:00:00Z', kind: null, redeemable: true, claimAccount: 'a' },
          { expiresAt: '2026-03-20T16:00:00Z', kind: null, redeemable: false, claimAccount: 'a' },
        ],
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
    onSettingsChange: vi.fn(),
  });
}

it('claims a connection account reset through the card the row belongs to', async () => {
  mocks.invoke.mockResolvedValue('success');
  renderResets('sub2api@2', 'codex');
  await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' }));
  // The row shows what the card's provider offers.
  expect(screen.getAllByRole('button', { name: /Use reset expiring/ })).toHaveLength(1);
  await fireEvent.click(screen.getByRole('button', { name: /Use reset expiring/ }));
  await fireEvent.click(screen.getByRole('button', { name: 'Use reset' }));
  await waitFor(() =>
    expect(mocks.invoke).toHaveBeenCalledWith('claim_reset_credit', {
      providerId: 'sub2api@2',
      account: 'a',
      expiresAt: '2026-03-10T16:00:00Z',
      kind: null,
      redeemRequestId: expect.any(String),
    }),
  );
});

it('words a connection account resets as its upstream', async () => {
  mocks.invoke.mockResolvedValue('uncertain');
  renderResets('cliproxyapi@claude', 'claude');
  await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' }));
  await fireEvent.click(screen.getByRole('button', { name: /Use reset expiring/ }));
  await fireEvent.click(screen.getByRole('button', { name: 'Use reset' }));
  expect(await screen.findByText(/Check the latest usage in Claude/)).toBeVisible();
});
