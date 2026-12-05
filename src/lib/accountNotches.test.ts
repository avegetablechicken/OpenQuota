import { describe, expect, it } from 'vitest';
import { accountBoundaries, accountNotchMask } from './accountNotches';

describe('accountNotchMask', () => {
  it('cuts nothing without a boundary', () => {
    expect(accountNotchMask([])).toBeNull();
  });

  it('notches both sides at each boundary, on half pixels', () => {
    expect(accountNotchMask([40.3, 90], 5)).toBe(
      [
        'radial-gradient(circle at 0 40.5px, #0000 5px, #000 5.5px)',
        'radial-gradient(circle at 100% 40.5px, #0000 5px, #000 5.5px)',
        'radial-gradient(circle at 0 90px, #0000 5px, #000 5.5px)',
        'radial-gradient(circle at 100% 90px, #0000 5px, #000 5.5px)',
      ].join(', '),
    );
  });
});

describe('accountBoundaries', () => {
  function box(element: Element, top: number, bottom: number) {
    element.getBoundingClientRect = () => ({ top, bottom }) as DOMRect;
  }

  it('finds where each account meets the next, from the card top, past other rows', () => {
    const card = document.createElement('section');
    card.innerHTML =
      '<div class="error"></div><section class="account"></section><section class="account"></section><section class="account"></section><button></button>';
    const [error, first, second, third, toggle] = card.children;
    box(card, 100, 400);
    box(error, 100, 120);
    box(first, 120, 200);
    box(second, 208, 300);
    box(third, 308, 380);
    box(toggle, 380, 400);
    expect(accountBoundaries(card, '.account')).toEqual([104, 204]);
  });
});
