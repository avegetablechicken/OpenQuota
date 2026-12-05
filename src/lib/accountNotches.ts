/// Several accounts share one card. The card stays one surface, but pinches in on both
/// sides wherever one account meets the next, so each account reads as its own block
/// without a line across the card.

/// How far each side pinches in.
export const ACCOUNT_NOTCH_RADIUS = 5;

/// The CSS mask that cuts a notch into both sides of the card at each of `boundaries`,
/// given in pixels from the card's top; none when there is nothing to cut.
export function accountNotchMask(boundaries: readonly number[], radius = ACCOUNT_NOTCH_RADIUS) {
  if (boundaries.length === 0) return null;
  const hole = `#0000 ${radius}px, #000 ${radius + 0.5}px`;
  return boundaries
    .flatMap((y) => {
      const at = `${Math.round(y * 2) / 2}px`;
      return [
        `radial-gradient(circle at 0 ${at}, ${hole})`,
        `radial-gradient(circle at 100% ${at}, ${hole})`,
      ];
    })
    .join(', ');
}

/// Where in `card` one account meets the next: midway between them, from the card's top.
export function accountBoundaries(card: HTMLElement, selector: string) {
  const top = card.getBoundingClientRect().top;
  const accounts = [...card.children].filter((child) => child.matches(selector));
  return accounts.slice(1).map((account, index) => {
    const above = accounts[index].getBoundingClientRect().bottom;
    return (above + account.getBoundingClientRect().top) / 2 - top;
  });
}

/// Keeps `card`'s `--account-notches` on its accounts' boundaries as they open, close,
/// come and go.
export function accountNotches(card: HTMLElement, selector: string) {
  let frame = 0;
  const update = () => {
    frame = 0;
    const mask = accountNotchMask(accountBoundaries(card, selector));
    if (mask) card.style.setProperty('--account-notches', mask);
    else card.style.removeProperty('--account-notches');
  };
  const schedule = () => {
    if (!frame) frame = requestAnimationFrame(update);
  };
  const resized = new ResizeObserver(schedule);
  const observeAccounts = () => {
    resized.disconnect();
    resized.observe(card);
    for (const child of card.children) {
      if (child.matches(selector)) resized.observe(child);
    }
    schedule();
  };
  const changed = new MutationObserver(observeAccounts);
  changed.observe(card, { childList: true });
  observeAccounts();
  return {
    update(next: string) {
      selector = next;
      observeAccounts();
    },
    destroy() {
      cancelAnimationFrame(frame);
      resized.disconnect();
      changed.disconnect();
      card.style.removeProperty('--account-notches');
    },
  };
}
