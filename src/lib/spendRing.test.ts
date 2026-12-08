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

  it('sweeps shared slices to their new shares and opens or closes the others at a boundary', () => {
    const from: SpendRingArc[] = [
      { id: 'claude', start: 0, end: 0.5 },
      { id: 'grok', start: 0.5, end: 0.6 },
      { id: 'codex', start: 0.6, end: 1 },
    ];
    const to: SpendRingArc[] = [
      { id: 'codex', start: 0, end: 0.7 },
      { id: 'cursor', start: 0.7, end: 0.8 },
      { id: 'claude', start: 0.8, end: 1 },
    ];
    const tween = interpolateSpendRingArcs(from, to);
    const byId = (arcs: SpendRingArc[]) => Object.fromEntries(arcs.map((arc) => [arc.id, arc]));

    const start = byId(tween(0));
    expect(start.codex).toEqual(from[2]);
    expect(start.claude).toEqual(from[0]);
    // Cursor opens where codex, the slice before it, ended.
    expect(start.cursor).toEqual({ id: 'cursor', start: 1, end: 1 });
    expect(start.grok).toEqual(from[1]);

    const end = byId(tween(1));
    expect(end.codex).toEqual(to[0]);
    expect(end.cursor).toEqual(to[1]);
    expect(end.claude).toEqual(to[2]);
    // Grok closes where claude, the slice before it, now ends.
    expect(end.grok).toEqual({ id: 'grok', start: 1, end: 1 });

    const middle = byId(tween(0.5));
    expect(middle.codex.start).toBeCloseTo(0.3, 10);
    expect(middle.codex.end).toBeCloseTo(0.85, 10);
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
