import { describe, expect, it } from 'vitest';
import {
  interpolateSpendRingArcs,
  ringSectorPath,
  spendRingArcs,
  type SpendRingArc,
  type SpendRingGeometry,
} from './spendRing';

const geometry: SpendRingGeometry = {
  ringDiameter: 104,
  innerRadiusRatio: 0.618,
  gapWidth: 1.6,
  cornerRadius: 3,
};

describe('Total Spend ring sectors', () => {
  it('closes the normalized ring and preserves a visible minimum slice', () => {
    const arcs = spendRingArcs([
      { id: 'cursor', value: 7_121.12 },
      { id: 'claude', value: 6_042.64 },
      { id: 'codex', value: 134.46 },
      { id: 'grok', value: 71.02 },
    ]);

    const grok = arcs.find((arc) => arc.id === 'grok')!;
    expect(arcs[0].start).toBe(0);
    expect(arcs.at(-1)?.end).toBeCloseTo(1, 10);
    expect(grok.end - grok.start).toBeGreaterThanOrEqual(0.02);
  });

  it('creates filled annular sectors with rounded inner and outer corners', () => {
    const arcs = spendRingArcs([
      { id: 'large', value: 999 },
      { id: 'tiny', value: 1 },
    ]);

    for (const arc of arcs) {
      const path = ringSectorPath(arc, geometry);
      expect(path).toMatch(/^M .* A .* Q .* L .* Q .* A .* Q .* L .* Q .* Z$/);
      expect(path).not.toContain('NaN');
    }
  });

  function expectClosedRing(arcs: SpendRingArc[]) {
    let cursor = 0;
    for (const arc of arcs) {
      expect(arc.start).toBeCloseTo(cursor, 10);
      expect(arc.end).toBeGreaterThanOrEqual(arc.start);
      cursor = arc.end;
    }
    expect(cursor).toBeCloseTo(1, 10);
  }

  it('keeps the ring closed when providers swap ranks without changing legend order', () => {
    const from = spendRingArcs([
      { id: 'a', value: 75 },
      { id: 'b', value: 25 },
    ]);
    const ranked = [
      { id: 'b', value: 75 },
      { id: 'a', value: 25 },
    ];
    const to = spendRingArcs(ranked);
    expect(ranked.map((entry) => entry.id)).toEqual(['b', 'a']);
    const tween = interpolateSpendRingArcs(from, to);
    expect(tween(0)).toEqual(from);
    expect(tween(1)).toEqual(to);
    expect(tween(0.5)).toEqual([
      { id: 'a', start: 0, end: 0.5 },
      { id: 'b', start: 0.5, end: 1 },
    ]);
    for (const t of [0, 0.25, 0.5, 0.75, 1, 1.02]) expectClosedRing(tween(t));
  });

  it('opens and closes slices at shared boundaries, including interrupted transitions', () => {
    const from = spendRingArcs([
      { id: 'claude', value: 5 },
      { id: 'grok', value: 1 },
      { id: 'codex', value: 4 },
    ]);
    const to = spendRingArcs([
      { id: 'codex', value: 7 },
      { id: 'cursor', value: 1 },
      { id: 'claude', value: 2 },
    ]);
    const tween = interpolateSpendRingArcs(from, to);
    const byId = (arcs: SpendRingArc[]) => Object.fromEntries(arcs.map((arc) => [arc.id, arc]));
    const start = byId(tween(0));
    const end = byId(tween(1));
    expect(start.cursor.start).toBe(start.codex.end);
    expect(start.cursor.end).toBe(start.cursor.start);
    expect(end.grok.start).toBe(end.cursor.end);
    expect(end.grok.end).toBe(end.grok.start);
    for (const arc of from) expect(start[arc.id]).toEqual(arc);
    for (const arc of to) expect(end[arc.id]).toEqual(arc);
    const middle = byId(tween(0.5));
    expect(middle.codex.start).toBeCloseTo(0.35, 10);
    expect(middle.codex.end).toBeCloseTo(0.9, 10);
    const interrupted = interpolateSpendRingArcs(tween(0.25), from);
    for (const t of [0, 0.25, 0.5, 0.75, 1, 1.02]) {
      expectClosedRing(tween(t));
      expectClosedRing(interrupted(t));
    }
  });

  it('drops slices an interrupted tween already closed', () => {
    const tween = interpolateSpendRingArcs(
      [
        { id: 'claude', start: 0, end: 1 },
        { id: 'grok', start: 1, end: 0.999 },
      ],
      [{ id: 'claude', start: 0, end: 1 }],
    );
    expect(tween(0).map((arc) => arc.id)).toEqual(['claude']);
  });
});
