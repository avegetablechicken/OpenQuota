import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import QuotaMetric from './QuotaMetric.svelte';
import type { QuotaWindow } from './types';

const now = Date.parse('2026-07-10T12:00:00Z');
const periodSeconds = 10_000;

afterEach(cleanup);

function quota(usedPercent: number, elapsedFraction = 0.5): QuotaWindow {
  return {
    id: 'weekly',
    label: 'Weekly',
    usedPercent,
    format: 'percent',
    usedValue: null,
    limitValue: null,
    estimated: false,
    periodSeconds,
    resetsAt: new Date(now + (1 - elapsedFraction) * periodSeconds * 1000).toISOString(),
  };
}

function show(
  value: QuotaWindow,
  onToggleReset = vi.fn(),
  usageDisplay: 'used' | 'left' = 'left',
  sessionWindow = false,
) {
  return {
    onToggleReset,
    ...render(QuotaMetric, {
      quota: value,
      sessionWindow,
      now,
      usageDisplay,
      resetDisplay: 'countdown',
      timeFormat: 'system',
      alwaysShowPacing: false,
      onToggleUsage: vi.fn(),
      onToggleReset,
    }),
  };
}

function showAlways(value: QuotaWindow) {
  return render(QuotaMetric, {
    quota: value,
    now,
    usageDisplay: 'left',
    resetDisplay: 'countdown',
    timeFormat: 'system',
    alwaysShowPacing: true,
    onToggleUsage: vi.fn(),
    onToggleReset: vi.fn(),
  });
}

describe('quota pacing presentation', () => {
  it('shows the flame, run-out time, and projection tooltip', async () => {
    const onToggleReset = vi.fn();
    const { container } = show(quota(60), onToggleReset);
    const warning = screen.getByRole('button', { name: 'Limit in 56m' });
    expect(container.querySelector('.pace-warning__icon')).toBeInTheDocument();
    expect(warning).toHaveAttribute('data-tooltip', '~20% over limit at reset');
    expect(container.querySelector('.meter-shell')).toHaveAttribute(
      'data-tooltip',
      '~20% over limit at reset',
    );
    expect(container.querySelector('.meter__fill')).toHaveStyle('--fill-percent: 40%');
    expect(screen.getByRole('button', { name: '40% left' })).toHaveAttribute(
      'data-tooltip',
      '60% used',
    );
    expect(screen.getByRole('button', { name: /Resets in/ })).toHaveAttribute(
      'data-tooltip',
      expect.stringContaining('Resets today at'),
    );
    await fireEvent.click(warning);
    expect(onToggleReset).toHaveBeenCalledOnce();
  });

  it('shows a flame without a misleading time at the exact-limit edge', () => {
    const { container } = show(quota(50));
    expect(screen.getByLabelText('Will reach limit')).toBeInTheDocument();
    expect(screen.queryByText(/Limit in/)).not.toBeInTheDocument();
    expect(container.querySelector('.pace-warning')).toHaveAttribute(
      'data-tooltip',
      '~100% used at reset',
    );
  });

  it('shows the rounded spare copy and projected-use tooltip when close', () => {
    show(quota(46));
    expect(screen.getByText('~8% spare')).toHaveAttribute('data-tooltip', '~92% used at reset');
  });

  it('frames the even-pace tick in the selected remaining mode', () => {
    const { container } = show(quota(30, 0.25));
    expect(container.querySelector('.meter__pace')).toHaveStyle('--pace-percent: 75%');
  });

  it.each(['used', 'left'] as const)('renders available zero usage in %s mode', (mode) => {
    const { container } = show(quota(0), vi.fn(), mode);
    expect(
      screen.getByRole('button', { name: mode === 'used' ? '0% used' : '100% left' }),
    ).toBeInTheDocument();
    expect(screen.queryByText('No data')).not.toBeInTheDocument();
    expect(container.querySelector('.pace-warning')).not.toBeInTheDocument();
    expect(container.querySelector('.meter-shell')).not.toHaveAttribute('data-tooltip');
  });

  it('keeps zero usage visible for a non-session window', () => {
    show(quota(0), vi.fn(), 'used');
    expect(screen.getByRole('button', { name: '0% used' })).toBeInTheDocument();
    expect(screen.queryByText('No data')).not.toBeInTheDocument();
  });

  it.each([0, 0.1])('shows an active session with %s percent usage as 0%%', (usedPercent) => {
    show({ ...quota(usedPercent), id: 'session', label: 'Session' }, vi.fn(), 'used');
    expect(screen.getByRole('button', { name: '0% used' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Resets in/ })).toBeInTheDocument();
    expect(screen.queryByText('No data')).not.toBeInTheDocument();
  });

  it('does not decorate unused non-session quotas as healthy pacing', () => {
    const { container } = showAlways(quota(0));
    expect(screen.queryByText(/left at reset/)).not.toBeInTheDocument();
    expect(container.querySelector('.meter__pace')).not.toBeInTheDocument();
    expect(container.querySelector('.meter-shell')).not.toHaveAttribute('data-tooltip');
  });

  it('renders provider-supplied count units instead of a hardcoded request label', () => {
    show({
      ...quota(24),
      id: 'requests',
      label: 'Requests',
      format: 'count',
      usedValue: 120,
      limitValue: 500,
      unit: 'searches',
    });
    expect(screen.getByRole('button', { name: '380 searches left' })).toHaveAttribute(
      'data-tooltip',
      '120 searches used',
    );
  });

  it('marks inferred quotas with their source note', () => {
    show({
      ...quota(24),
      estimated: true,
      sourceNote: 'Estimated from local records.',
    });

    expect(screen.getByLabelText('Estimated quota')).toHaveAttribute(
      'data-tooltip',
      'Estimated from local records.',
    );
  });
});

it('uses the server clock for the rendered reset countdown', () => {
  const value = quota(2);
  value.resetsAt = new Date(now + (6 * 3600 + 4 * 3600 + 48 * 60) * 1000).toISOString();
  value.clockOffsetSeconds = 6 * 3600;
  show(value);
  expect(screen.getByRole('button', { name: 'Resets in 4h 48m' })).toBeInTheDocument();
});

it.each([
  [0.1, '0% used', '100% left', 0, 100],
  [25.5, '25% used', '75% left', 25, 75],
  [29, '29% used', '71% left', 29, 71],
  [99.9, '99% used', '1% left', 99, 1],
  [100, '100% used', '0% left', 100, 0],
])(
  'floors used and ceils remaining for %s percent',
  (usedPercent, usedLabel, leftLabel, usedFill, leftFill) => {
    const usedView = show(quota(usedPercent), vi.fn(), 'used');
    expect(screen.getByRole('button', { name: usedLabel })).toHaveAttribute(
      'data-tooltip',
      leftLabel,
    );
    expect(usedView.container.querySelector('.meter__fill')).toHaveStyle(
      `--fill-percent: ${usedFill}%`,
    );
    usedView.unmount();

    const leftView = show(quota(usedPercent), vi.fn(), 'left');
    expect(screen.getByRole('button', { name: leftLabel })).toHaveAttribute(
      'data-tooltip',
      usedLabel,
    );
    expect(leftView.container.querySelector('.meter__fill')).toHaveStyle(
      `--fill-percent: ${leftFill}%`,
    );
  },
);

it('uses floored used percent for fallback meter severity thresholds', () => {
  for (const [usedPercent, tone] of [
    [79.9, 'normal'],
    [80, 'warning'],
    [89.9, 'warning'],
    [90, 'critical'],
  ] as const) {
    const { container, unmount } = show({ ...quota(usedPercent), resetsAt: null }, vi.fn(), 'used');
    expect(container.querySelector(`.meter--${tone}`)).toBeInTheDocument();
    unmount();
  }
});

describe('unstarted sessions', () => {
  it('show their 0% reading with Not started instead of a reset', () => {
    show({ ...quota(0), resetsAt: null }, vi.fn(), 'used', true);
    expect(screen.getByRole('button', { name: '0% used' })).toBeInTheDocument();
    expect(screen.getByText('Not started')).toBeInTheDocument();
    expect(screen.queryByText('Reset unavailable')).not.toBeInTheDocument();
  });

  it('keep reset text for started sessions and other windows', () => {
    for (const [value, sessionWindow] of [
      [quota(0), true],
      [{ ...quota(1), resetsAt: null }, true],
      [{ ...quota(0), resetsAt: null }, false],
    ] as const) {
      const { unmount } = show(value, vi.fn(), 'used', sessionWindow);
      expect(screen.queryByText('Not started')).not.toBeInTheDocument();
      unmount();
    }
  });
});

describe('compact quota line', () => {
  function showCompact(value: QuotaWindow, onToggleUsage = vi.fn(), onToggleReset = vi.fn()) {
    render(QuotaMetric, {
      quota: value,
      now,
      usageDisplay: 'used',
      resetDisplay: 'countdown',
      timeFormat: 'system',
      alwaysShowPacing: false,
      compact: true,
      onToggleUsage,
      onToggleReset,
    });
    return { onToggleUsage, onToggleReset };
  }

  it('puts the reading and a short reset beside the label', async () => {
    const { onToggleUsage, onToggleReset } = showCompact(quota(20));
    const line = screen.getByRole('region', { name: 'Weekly quota' });
    expect(line).toHaveClass('quota-line');
    expect(screen.getByRole('heading', { name: 'Weekly' })).toBeInTheDocument();
    expect(screen.getByRole('progressbar', { name: 'Weekly used' })).toHaveAttribute(
      'aria-valuenow',
      '20',
    );
    await fireEvent.click(screen.getByRole('button', { name: '20% used' }));
    await fireEvent.click(screen.getByRole('button', { name: '1h 24m' }));
    expect(onToggleUsage).toHaveBeenCalledOnce();
    expect(onToggleReset).toHaveBeenCalledOnce();
  });

  it('marks a quota that will run out with a flame that names when', () => {
    showCompact(quota(90, 0.3));
    const flame = screen.getByRole('img', { name: /^Limit in / });
    expect(flame.closest('.quota-line')).toHaveClass('quota-line--pacing');
  });
});
