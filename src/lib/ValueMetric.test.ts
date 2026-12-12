import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import ValueMetric from './ValueMetric.svelte';

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }));

/** Codex credits as the official reading offers them: each usable, naming no account. */
function codexResets(expiries: string[]) {
  return expiries.map((expiresAt) => ({ expiresAt, kind: null, redeemable: true }));
}

describe('ValueMetric', () => {
  beforeEach(() => {
    mocks.invoke.mockReset();
    const stored = new Map<string, string>();
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => stored.get(key) ?? null,
      setItem: (key: string, value: string) => stored.set(key, value),
      removeItem: (key: string) => stored.delete(key),
    });
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });
  it('renders combined credit values with an exact tooltip for large balances', () => {
    render(ValueMetric, {
      label: 'Extra Usage',
      metric: {
        id: 'credits',
        label: 'Extra Usage',
        values: [
          { number: 1200, kind: 'dollars', estimated: false },
          { number: 30000, kind: 'count', label: 'credits', estimated: false },
        ],
        expiriesAt: [],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'codex',
    });

    expect(screen.getByText('$1.2K · 30K credits')).toHaveAttribute(
      'data-tooltip',
      '$1,200.00 · 30,000 credits',
    );
  });

  it('marks only value rows that contain an estimated value', () => {
    render(ValueMetric, {
      label: 'Extra Usage',
      metric: {
        id: 'credits',
        label: 'Extra Usage',
        values: [
          { number: 4, kind: 'dollars', estimated: true },
          { number: 100, kind: 'count', label: 'credits', estimated: false },
        ],
        expiriesAt: [],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'codex',
    });

    expect(screen.getByLabelText('Estimated value')).toHaveAttribute(
      'data-tooltip',
      'Estimated locally, so it may differ from billed usage.',
    );
  });

  it('opens a sorted reset-expiry timeline and distinguishes count-only fallback', async () => {
    const { rerender } = render(ValueMetric, {
      label: 'Rate Limit Resets',
      metric: {
        id: 'rateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 2, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-02-20T19:00:00Z', '2026-02-20T17:30:00Z'],
        resetCredits: codexResets(['2026-02-20T19:00:00Z', '2026-02-20T17:30:00Z']),
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'codex',
    });

    const trigger = screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    await fireEvent.click(trigger);
    expect(screen.getByRole('dialog', { name: 'Rate Limit Resets details' })).toBeVisible();
    expect(screen.getByText('1h 30m')).toBeInTheDocument();
    expect(screen.getByText('3h')).toBeInTheDocument();

    rerender({
      label: 'Rate Limit Resets',
      metric: {
        id: 'rateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 3, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: [],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'codex',
    });
    expect(screen.getAllByText('3 available')).toHaveLength(2);
    expect(screen.getByText('Expiry times unavailable')).toBeInTheDocument();
  });

  it('opens a clicked reset-expiry timeline below its trigger', async () => {
    render(ValueMetric, {
      label: 'Rate Limit Resets',
      metric: {
        id: 'rateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 2, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-02-20T19:00:00Z', '2026-02-20T17:30:00Z'],
        resetCredits: codexResets(['2026-02-20T19:00:00Z', '2026-02-20T17:30:00Z']),
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'codex',
    });
    const trigger = screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' });
    vi.spyOn(trigger, 'getBoundingClientRect').mockReturnValue({
      top: 240,
      bottom: 260,
      left: 0,
      right: 100,
      width: 100,
      height: 20,
      x: 0,
      y: 240,
      toJSON: () => ({}),
    });

    await fireEvent.click(trigger);

    expect(screen.getByRole('dialog', { name: 'Rate Limit Resets details' }).style.top).toBe(
      '267px',
    );
  });

  it('requires confirmation and claims one explicitly selected reset credit', async () => {
    mocks.invoke.mockResolvedValue('success');
    render(ValueMetric, {
      label: 'Rate Limit Resets',
      metric: {
        id: 'rateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 1, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-02-20T19:00:00Z'],
        resetCredits: codexResets(['2026-02-20T19:00:00Z']),
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'codex',
    });

    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 1 available' }));
    await fireEvent.click(screen.getByRole('button', { name: /Use reset expiring/ }));
    expect(mocks.invoke).not.toHaveBeenCalled();
    expect(screen.getByRole('group', { name: 'Use this reset?' })).toHaveAccessibleDescription(
      "Immediately reset your usage limits. This can't be undone.",
    );
    expect(
      screen.getByText("Immediately reset your usage limits. This can't be undone."),
    ).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Cancel' })).toHaveFocus());
    await fireEvent.click(screen.getByRole('button', { name: 'Use reset' }));

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith('claim_reset_credit', {
        providerId: 'codex',
        account: null,
        expiresAt: '2026-02-20T19:00:00Z',
        kind: null,
        redeemRequestId: expect.any(String),
      }),
    );
    expect(await screen.findByText('Reset applied.')).toBeInTheDocument();
  });

  it('keeps reset confirmation open when focus moves into the detail panel', async () => {
    vi.useFakeTimers();
    try {
      render(ValueMetric, {
        label: 'Rate Limit Resets',
        metric: {
          id: 'rateLimitResets',
          label: 'Rate Limit Resets',
          values: [{ number: 1, kind: 'count', label: 'available', estimated: false }],
          expiriesAt: ['2026-02-20T19:00:00Z'],
          resetCredits: codexResets(['2026-02-20T19:00:00Z']),
        },
        now: Date.parse('2026-02-20T16:00:00Z'),
        timeFormat: 'twentyFourHour',
        providerId: 'codex',
      });

      const trigger = screen.getByRole('button', { name: 'Rate Limit Resets: 1 available' });
      trigger.focus();
      await fireEvent.click(trigger);

      const use = screen.getByRole('button', { name: /Use reset expiring/ });
      use.focus();
      await fireEvent.click(use);
      await vi.advanceTimersByTimeAsync(181);

      expect(screen.getByText('Use this reset?')).toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'Cancel' })).toHaveFocus();
      expect(screen.getByRole('dialog', { name: 'Rate Limit Resets details' })).toBeVisible();
      expect(mocks.invoke).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it('behaves as an anchored popover and closes with Escape', async () => {
    vi.useFakeTimers();
    try {
      render(ValueMetric, {
        label: 'Rate Limit Resets',
        metric: {
          id: 'rateLimitResets',
          label: 'Rate Limit Resets',
          values: [{ number: 1, kind: 'count', label: 'available', estimated: false }],
          expiriesAt: ['2026-02-20T19:00:00Z'],
          resetCredits: codexResets(['2026-02-20T19:00:00Z']),
        },
        now: Date.parse('2026-02-20T16:00:00Z'),
        timeFormat: 'twentyFourHour',
        providerId: 'codex',
      });

      await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 1 available' }));
      expect(screen.queryByLabelText('Drag Rate Limit Resets panel')).not.toBeInTheDocument();
      expect(
        screen.queryByRole('button', { name: 'Close Rate Limit Resets' }),
      ).not.toBeInTheDocument();

      const use = screen.getByRole('button', { name: /Use reset expiring/ });
      await fireEvent.click(use);
      let cancel = screen.getByRole('button', { name: 'Cancel' });
      await vi.waitFor(() => expect(cancel).toHaveFocus());
      await fireEvent.click(cancel);
      expect(screen.queryByText('Use this reset?')).not.toBeInTheDocument();
      let restoredUse = screen.getByRole('button', { name: /Use reset expiring/ });
      await vi.waitFor(() => expect(restoredUse).toHaveFocus());

      await fireEvent.click(restoredUse);
      cancel = screen.getByRole('button', { name: 'Cancel' });
      await vi.waitFor(() => expect(cancel).toHaveFocus());
      await fireEvent.keyDown(cancel, { key: 'Escape' });
      expect(screen.queryByText('Use this reset?')).not.toBeInTheDocument();
      const dialog = screen.getByRole('dialog', { name: 'Rate Limit Resets details' });
      expect(dialog).toBeVisible();
      restoredUse = screen.getByRole('button', { name: /Use reset expiring/ });
      await vi.waitFor(() => expect(restoredUse).toHaveFocus());
      await fireEvent.mouseLeave(dialog);
      await vi.advanceTimersByTimeAsync(181);
      expect(dialog).toBeVisible();

      await fireEvent.keyDown(restoredUse, { key: 'Escape' });
      expect(
        screen.queryByRole('dialog', { name: 'Rate Limit Resets details' }),
      ).not.toBeInTheDocument();
      await vi.waitFor(() =>
        expect(
          screen.getByRole('button', { name: 'Rate Limit Resets: 1 available' }),
        ).toHaveFocus(),
      );
      await vi.advanceTimersByTimeAsync(351);
      expect(
        screen.queryByRole('dialog', { name: 'Rate Limit Resets details' }),
      ).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it('closes on external scroll without stealing focus back to the trigger', async () => {
    vi.useFakeTimers();
    try {
      render(ValueMetric, {
        label: 'Rate Limit Resets',
        now: Date.parse('2026-10-08T12:00:00Z'),
        timeFormat: 'system',
        providerId: 'codex',
        metric: {
          id: 'rateLimitResets',
          label: 'Rate Limit Resets',
          values: [{ number: 1, kind: 'count', label: 'available', estimated: false }],
          expiriesAt: ['2026-10-09T12:00:00Z'],
          resetCredits: codexResets(['2026-10-09T12:00:00Z']),
        },
      });
      const trigger = screen.getByRole('button', { name: 'Rate Limit Resets: 1 available' });
      await fireEvent.mouseEnter(trigger);
      await vi.advanceTimersByTimeAsync(350);
      expect(screen.getByRole('dialog', { name: 'Rate Limit Resets details' })).toBeVisible();

      window.dispatchEvent(new Event('scroll'));
      await vi.waitFor(() =>
        expect(
          screen.queryByRole('dialog', { name: 'Rate Limit Resets details' }),
        ).not.toBeInTheDocument(),
      );
      expect(trigger).not.toHaveFocus();
    } finally {
      vi.useRealTimers();
    }
  });

  it('distinguishes a zero Claude reset balance from unavailable data', async () => {
    const props = {
      label: 'Rate Limit Resets',
      now: Date.parse('2026-12-13T00:00:00Z'),
      timeFormat: 'twentyFourHour' as const,
      providerId: 'claude',
    };
    const { rerender } = render(ValueMetric, { ...props, metric: null });
    expect(screen.getByText('No data')).toBeInTheDocument();
    await rerender({
      ...props,
      metric: {
        id: 'claudeRateLimitResets',
        label: props.label,
        values: [{ number: 0, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: [],
        resetCredits: [],
      },
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 0 available' }));
    expect(screen.getByText('No rate limit resets available')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Use reset/ })).not.toBeInTheDocument();
    expect(mocks.invoke).not.toHaveBeenCalled();
  });

  it('shows Claude reset kinds, enforces redeemability, and invokes the Claude claim command', async () => {
    mocks.invoke.mockResolvedValue('success');
    render(ValueMetric, {
      label: 'Rate Limit Resets',
      metric: {
        id: 'claudeRateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 2, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-02-20T19:00:00Z', '2026-03-01T19:00:00Z'],
        resetCredits: [
          {
            expiresAt: '2026-02-20T19:00:00Z',
            kind: 'fable',
            redeemable: true,
            claimAccount: 'account-a',
          },
          { expiresAt: '2026-03-01T19:00:00Z', kind: 'full', redeemable: false },
        ],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'claude',
    });

    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' }));
    expect(screen.getByText('Fable')).toBeInTheDocument();
    expect(screen.getByText('Full')).toBeInTheDocument();

    // Only the usable reset offers Use; the other keeps its countdown on hover.
    const buttons = screen.getAllByRole('button', { name: /Use reset expiring/ });
    expect(buttons).toHaveLength(1);
    expect(buttons[0]).toBeEnabled();

    await fireEvent.click(buttons[0]);
    expect(
      screen.getByText("Restore Fable weekly usage and refill your session. This can't be undone."),
    ).toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: 'Use reset' }));

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith('claim_reset_credit', {
        providerId: 'claude',
        expiresAt: '2026-02-20T19:00:00Z',
        kind: 'fable',
        account: 'account-a',
        redeemRequestId: expect.any(String),
      }),
    );
    expect(await screen.findByText('Reset applied.')).toBeInTheDocument();
  });

  it('offers no claim from an older snapshot that names no credits', async () => {
    render(ValueMetric, {
      label: 'Rate Limit Resets',
      metric: {
        id: 'rateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 1, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-02-20T19:00:00Z'],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'codex',
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 1 available' }));
    expect(screen.queryByRole('button', { name: /Use reset expiring/ })).not.toBeInTheDocument();
    expect(screen.getByText('3h')).toBeVisible();
    expect(mocks.invoke).not.toHaveBeenCalled();
  });

  it('claims a connection account reset through its card, as the card offers it', async () => {
    mocks.invoke.mockResolvedValue('success');
    render(ValueMetric, {
      label: 'Rate Limit Resets',
      metric: {
        id: 'sub2apiRateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 2, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-02-20T17:30:00Z', '2026-02-20T19:00:00Z'],
        resetCredits: [
          { expiresAt: '2026-02-20T19:00:00Z', kind: 'full', redeemable: true, claimAccount: '7' },
          {
            expiresAt: '2026-02-20T17:30:00Z',
            kind: 'fable',
            redeemable: false,
            claimAccount: '7',
          },
        ],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'sub2api@2',
      upstreamProviderId: 'claude',
    });

    const trigger = screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' });
    expect(trigger.querySelector('.expiry-dot--critical')).not.toBeNull();
    await fireEvent.click(trigger);
    const dialog = screen.getByRole('dialog', { name: 'Rate Limit Resets details' });
    expect(
      [...dialog.querySelectorAll('.reset-entry')].map((entry) => [
        entry.querySelector('.reset-entry-label')?.textContent?.replace(/\s+/g, ' ').trim(),
        entry.querySelector('.reset-use') !== null,
      ]),
    ).toEqual([
      [expect.stringContaining('Fable'), false],
      [expect.stringContaining('Full'), true],
    ]);
    await fireEvent.click(screen.getByRole('button', { name: /Use reset expiring/ }));
    await fireEvent.click(screen.getByRole('button', { name: 'Use reset' }));

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith('claim_reset_credit', {
        providerId: 'sub2api@2',
        account: '7',
        expiresAt: '2026-02-20T19:00:00Z',
        kind: 'full',
        redeemRequestId: expect.any(String),
      }),
    );
    expect(await screen.findByText('Reset applied.')).toBeInTheDocument();
  });

  it('shows a connection account Codex reset as the official Codex card shows it', async () => {
    render(ValueMetric, {
      label: 'Rate Limit Resets',
      metric: {
        id: 'sub2apiRateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 1, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-03-10T16:00:00Z'],
        resetCredits: [
          { expiresAt: '2026-03-10T16:00:00Z', kind: null, redeemable: true, claimAccount: 'a' },
        ],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'cliproxyapi@codex',
      upstreamProviderId: 'codex',
    });

    const trigger = screen.getByRole('button', { name: 'Rate Limit Resets: 1 available' });
    // No kind: no label and no partial-reset mark, as on the Codex card.
    expect(trigger.querySelector('.value-estimate')).toBeNull();
    await fireEvent.click(trigger);
    expect(screen.getByText('18d 0h')).toBeVisible();
    expect(document.querySelector('.reset-kind')).toBeNull();
    expect(screen.getByRole('button', { name: /Use reset expiring/ })).toBeEnabled();
  });

  it('keeps one card unresolved claim apart from another card', async () => {
    mocks.invoke.mockRejectedValueOnce(new Error('lost')).mockResolvedValue({ providers: {} });
    render(ValueMetric, {
      label: 'Rate Limit Resets',
      metric: {
        id: 'sub2apiRateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 1, kind: 'count', label: 'available', estimated: false }],
        expiriesAt: ['2026-02-20T19:00:00Z'],
        resetCredits: [
          {
            expiresAt: '2026-02-20T19:00:00Z',
            kind: 'full',
            redeemable: true,
            claimAccount: 'abc',
          },
        ],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour',
      providerId: 'cliproxyapi@claude',
      upstreamProviderId: 'claude',
    });
    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 1 available' }));
    await fireEvent.click(screen.getByRole('button', { name: /Use reset expiring/ }));
    await fireEvent.click(screen.getByRole('button', { name: 'Use reset' }));

    expect(await screen.findByText(/The reset may have been applied/)).toBeInTheDocument();
    expect(mocks.invoke).toHaveBeenCalledWith('refresh_provider_usage', {
      providerId: 'cliproxyapi@claude',
    });
    expect(screen.getByRole('button', { name: /Use reset expiring/ })).toBeDisabled();
    // Recorded under the card, so a local Claude login's same reset stays usable.
    const saved = localStorage.getItem(
      'openquota.reset-claim.v1:cliproxyapi@claude:abc:2026-02-20T19:00:00Z:full',
    );
    expect(JSON.parse(saved ?? 'null')).toMatchObject({ status: 'uncertain' });
    expect(
      localStorage.getItem('openquota.reset-claim.v1:claude:abc:2026-02-20T19:00:00Z:full'),
    ).toBeNull();
  });

  function claudeResetProps(account: string) {
    return {
      label: 'Rate Limit Resets',
      metric: {
        id: 'claudeRateLimitResets',
        label: 'Rate Limit Resets',
        values: [{ number: 2, kind: 'count' as const, label: 'available', estimated: false }],
        expiriesAt: ['2026-02-20T19:00:00Z'],
        resetCredits: [
          {
            expiresAt: '2026-02-20T19:00:00Z',
            kind: 'fable' as const,
            redeemable: true,
            claimAccount: account,
          },
        ],
      },
      now: Date.parse('2026-02-20T16:00:00Z'),
      timeFormat: 'twentyFourHour' as const,
      providerId: 'claude',
    };
  }

  async function openAndClaim() {
    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' }));
    await fireEvent.click(screen.getByRole('button', { name: /Use reset expiring/ }));
    await fireEvent.click(screen.getByRole('button', { name: 'Use reset' }));
  }

  it('keeps an uncertain debit blocked after the popover and its parent are remounted', async () => {
    mocks.invoke.mockResolvedValue('uncertain');
    const props = claudeResetProps('uncertain-account');
    const rendered = render(ValueMetric, props);
    await openAndClaim();
    expect(await screen.findByText(/The reset may have been applied/)).toBeVisible();
    expect(screen.queryByText('Could not use this reset. Try again.')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Use reset expiring/ })).toBeDisabled();
    const first = mocks.invoke.mock.calls[0][1].redeemRequestId;
    await fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' }));
    expect(screen.getByRole('button', { name: /Use reset expiring/ })).toBeDisabled();
    rendered.unmount();
    render(ValueMetric, props);
    await fireEvent.click(screen.getByRole('button', { name: 'Rate Limit Resets: 2 available' }));
    expect(screen.getByRole('button', { name: /Use reset expiring/ })).toBeDisabled();
    expect(mocks.invoke).toHaveBeenCalledTimes(1);
    const saved = localStorage.getItem(
      'openquota.reset-claim.v1:claude:uncertain-account:2026-02-20T19:00:00Z:fable',
    );
    expect(JSON.parse(saved!)).toEqual({ requestId: first, status: 'uncertain' });
  });

  it('keeps the same request ID for a retryable failure after remounting', async () => {
    mocks.invoke.mockResolvedValueOnce('failed').mockResolvedValueOnce('success');
    const props = claudeResetProps('retryable-account');
    const rendered = render(ValueMetric, props);
    await openAndClaim();
    expect(await screen.findByText('Could not use this reset. Try again.')).toBeVisible();
    const first = mocks.invoke.mock.calls[0][1].redeemRequestId;
    rendered.unmount();
    render(ValueMetric, props);
    await openAndClaim();
    expect(await screen.findByText('Reset applied.')).toBeVisible();
    expect(mocks.invoke.mock.calls[1][1].redeemRequestId).toBe(first);
  });

  it('refreshes usage and blocks resending when the claim invocation loses its response', async () => {
    mocks.invoke.mockRejectedValueOnce(new Error('connection lost')).mockResolvedValueOnce({});
    render(ValueMetric, claudeResetProps('lost-response-account'));
    await openAndClaim();
    expect(await screen.findByText(/The reset may have been applied/)).toBeVisible();
    expect(mocks.invoke).toHaveBeenCalledWith('refresh_provider_usage', { providerId: 'claude' });
    expect(screen.getByRole('button', { name: /Use reset expiring/ })).toBeDisabled();
  });

  it('clears the result when the displayed account or reset entries change', async () => {
    mocks.invoke.mockResolvedValue('success');
    const first = claudeResetProps('result-account-a');
    const rendered = render(ValueMetric, first);
    await openAndClaim();
    expect(await screen.findByText('Reset applied.')).toBeVisible();
    await rendered.rerender(claudeResetProps('result-account-b'));
    expect(screen.queryByText('Reset applied.')).not.toBeInTheDocument();
    await rendered.rerender(first);
    expect(screen.queryByText('Reset applied.')).not.toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: /Use reset expiring/ }));
    await fireEvent.click(screen.getByRole('button', { name: 'Use reset' }));
    expect(await screen.findByText('Reset applied.')).toBeVisible();
    await rendered.rerender({
      ...first,
      metric: { ...first.metric, resetCredits: [], expiriesAt: [] },
    });
    expect(screen.queryByText('Reset applied.')).not.toBeInTheDocument();
  });

  it('does not publish a late claim result under a different displayed account', async () => {
    let resolve!: (outcome: string) => void;
    mocks.invoke.mockReturnValue(
      new Promise<string>((done) => {
        resolve = done;
      }),
    );
    const rendered = render(ValueMetric, claudeResetProps('pending-result-account-a'));
    await openAndClaim();
    await rendered.rerender(claudeResetProps('pending-result-account-b'));
    resolve('success');
    await waitFor(() =>
      expect(screen.getByRole('button', { name: /Use reset expiring/ })).toBeEnabled(),
    );
    expect(screen.queryByText('Reset applied.')).not.toBeInTheDocument();
  });
});
