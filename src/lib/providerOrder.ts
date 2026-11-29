import type { ProviderLayout } from './types';

/**
 * Moves a block of enabled providers to where `target`'s block is, as a drag in Customize does:
 * after it when dragged down, before it when dragged up. A block is one provider, or every
 * enabled card of a CLIProxyAPI server, which moves as one. Disabled providers stay at the end.
 * Returns null when either block has no enabled provider.
 */
export function moveProviderBlock(
  providers: ProviderLayout[],
  dragged: readonly string[],
  target: readonly string[],
): ProviderLayout[] | null {
  const enabled = providers.filter((provider) => provider.enabled);
  const from = enabled.findIndex((provider) => dragged.includes(provider.id));
  const to = enabled.findIndex((provider) => target.includes(provider.id));
  if (from < 0 || to < 0 || dragged.some((id) => target.includes(id))) return null;
  const moving = enabled.filter((provider) => dragged.includes(provider.id));
  const rest = enabled.filter((provider) => !dragged.includes(provider.id));
  let at = rest.findIndex((provider) => target.includes(provider.id));
  if (from < to) {
    while (at + 1 < rest.length && target.includes(rest[at + 1].id)) at += 1;
    at += 1;
  }
  rest.splice(at, 0, ...moving);
  return [...rest, ...providers.filter((provider) => !provider.enabled)];
}
