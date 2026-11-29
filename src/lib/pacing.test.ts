import { describe, expect, it } from 'vitest';
import {
  compactDeadline,
  formatLimit,
  formatReset,
  paceTooltip,
  projectPace,
  quotaNow,
} from './pacing';
import type { QuotaWindow } from './types';

const now = new Date('2026-07-10T12:00:00Z').getTime();
function quota(
  usedPercent: number,
  elapsedFraction: number,
  overrides: Partial<QuotaWindow> = {},
): QuotaWindow {
  const periodSeconds = 10_000;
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
    ...overrides,
  };
}

describe('quota pacing', () => {
  it('distinguishes healthy, close, and running-out projections', () => {
    const healthy = projectPace(quota(30, 0.5), now);
    const close = projectPace(quota(46, 0.5), now);
    const runningOut = projectPace(quota(60, 0.5), now);
    expect(healthy.severity).toBe('healthy');
    expect(close.severity).toBe('close');
    expect(runningOut.severity).toBe('runningOut');
    expect(paceTooltip(healthy)).toBe('~40% left at reset');
    expect(paceTooltip(close)).toBe('~92% used at reset');
    expect(paceTooltip(runningOut)).toBe('~20% over limit at reset');
    expect(runningOut.runOutAt).toBeGreaterThan(now);
  });

  it('starts pacing after one percent of the period with a one-minute floor', () => {
    const ready = projectPace(quota(1, 0.015), now);
    expect(ready.severity).toBe('healthy');
    expect(ready.projectedUsedPercent).toBeCloseTo(66.666, 2);
    expect(projectPace(quota(1, 0.009), now).projectedUsedPercent).toBeNull();
  });

  it('rejects alarming projections while less than five percent is used', () => {
    const projection = projectPace(quota(4, 0.02), now);
    expect(projection.severity).toBe('level');
    expect(projection.projectedUsedPercent).toBeNull();
    expect(projection.runOutAt).toBeNull();
  });

  it('keeps exact and clamped zero usage untracked', () => {
    const untracked = {
      severity: 'level',
      projectedUsedPercent: null,
      evenPacePercent: null,
      runOutAt: null,
    };
    expect(projectPace(quota(0, 0.5), now)).toEqual(untracked);
    expect(projectPace(quota(-0.1, 0.5), now)).toEqual(untracked);
  });

  it('shows only the flame when the projection lands at the limit or rounds to no spare', () => {
    const exact = projectPace(quota(50, 0.5), now);
    const roundedToZero = projectPace(quota(49.8, 0.5), now);
    expect(exact).toMatchObject({ severity: 'runningOut', runOutAt: null });
    expect(roundedToZero).toMatchObject({ severity: 'runningOut', runOutAt: null });
    expect(paceTooltip(exact)).toBe('~100% used at reset');
    expect(paceTooltip(roundedToZero)).toBe('~100% used at reset');
  });

  it('uses the displayed precision to decide when the limit is reached', () => {
    expect(projectPace(quota(99.5, 0.5, { resetsAt: null }), now).severity).toBe('level');
    expect(projectPace(quota(99.9, 0.5, { resetsAt: null }), now).severity).toBe('level');
    expect(projectPace(quota(100, 0.5, { resetsAt: null }), now).severity).toBe('spent');
    expect(
      projectPace(
        quota(99, 0.5, {
          format: 'dollars',
          usedValue: 9.996,
          limitValue: 10,
          resetsAt: null,
        }),
        now,
      ).severity,
    ).toBe('spent');
  });

  it('drops the prefix of a reset for a quota on one short line', () => {
    expect(compactDeadline('Resets in 3d 7h')).toBe('3d 7h');
    expect(compactDeadline('Resets soon')).toBe('Soon');
    expect(compactDeadline('Resets tomorrow at 9:00')).toBe('Tomorrow 9:00');
    expect(compactDeadline('Resets Dec 3 at 14:00')).toBe('Dec 3 14:00');
    expect(compactDeadline('Reset unavailable')).toBe('—');
  });

  it('supports countdown and exact reset modes', () => {
    const reset = new Date(now + 90 * 60_000).toISOString();
    expect(formatReset(reset, now, 'countdown')).toBe('Resets in 1h 30m');
    const laterToday = new Date(now);
    laterToday.setHours(23, 59, 0, 0);
    expect(formatReset(laterToday.toISOString(), now, 'exact')).toContain('Resets today at');
    expect(formatLimit(now + 39 * 60_000, now, 'countdown')).toBe('Limit in 39m');
    expect(formatLimit(now + 5 * 60_000, now, 'countdown')).toBe('Limit soon');
    expect(formatReset(new Date(now + 60 * 60_000).toISOString(), now, 'countdown')).toBe(
      'Resets in 1h',
    );
    expect(formatReset(new Date(now - 1).toISOString(), now, 'exact')).toBe('Resets soon');
    const tomorrow = new Date(now);
    tomorrow.setDate(tomorrow.getDate() + 1);
    tomorrow.setHours(12, 0, 0, 0);
    expect(formatReset(tomorrow.toISOString(), now, 'exact')).toContain('Resets tomorrow at');
    expect(formatReset(new Date(now + 72 * 60 * 60_000).toISOString(), now, 'exact')).toMatch(
      /^Resets .+ at /,
    );
  });

  it('honors explicit 12-hour and 24-hour clock preferences', () => {
    const reset = new Date('2026-07-10T18:30:00Z').toISOString();
    const twelveHour = formatReset(reset, now, 'exact', 'twelveHour');
    const twentyFourHour = formatReset(reset, now, 'exact', 'twentyFourHour');
    const dayPeriod = new Intl.DateTimeFormat([], { hour: '2-digit', hour12: true })
      .formatToParts(new Date(reset))
      .find((part) => part.type === 'dayPeriod')?.value;
    expect(dayPeriod).toBeTruthy();
    expect(twelveHour).toContain(dayPeriod);
    expect(twentyFourHour).not.toContain(dayPeriod);
  });
});

describe('server clock correction', () => {
  it('corrects slow and fast clocks without changing the reset timestamp', () => {
    const reset = '2026-07-10T16:48:00Z';
    for (const offset of [6 * 3600, -6 * 3600, 0]) {
      const localNow = now - offset * 1000;
      const window = quota(25, 0.5, { resetsAt: reset, clockOffsetSeconds: offset });
      expect(formatReset(window.resetsAt, quotaNow(window, localNow), 'countdown')).toBe(
        'Resets in 4h 48m',
      );
      expect(projectPace(window, localNow)).toEqual(
        projectPace({ ...window, clockOffsetSeconds: null }, now),
      );
      expect(window.resetsAt).toBe(reset);
    }
  });
  it('treats equivalent time zones equally and supports old cached windows', () => {
    expect(formatReset('2026-07-11T00:48:00+08:00', now, 'countdown')).toBe(
      formatReset('2026-07-10T16:48:00Z', now, 'countdown'),
    );
    expect(quotaNow(quota(25, 0.5), now)).toBe(now);
  });
});
