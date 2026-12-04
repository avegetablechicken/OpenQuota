import { describe, expect, it } from 'vitest';
import { ProviderCatalogIndex } from './metrics';
import { isDashboardCard, moveProviderBlock } from './providerOrder';
import type { ProviderLayout } from './types';

function layouts(ids: string) {
  return ids.split(' ').map((id): ProviderLayout => ({
    id: id.replace('!', ''),
    enabled: !id.endsWith('!'),
    detected: true,
    expanded: false,
    metrics: [],
  }));
}

function ids(providers: ProviderLayout[] | null) {
  return providers?.map((provider) => provider.id).join(' ');
}

describe('moveProviderBlock', () => {
  const server = ['c1', 'c2', 'c3'];

  it('moves one provider as a drag always did', () => {
    const providers = layouts('a b c d!');
    expect(ids(moveProviderBlock(providers, ['a'], ['c']))).toBe('b c a d');
    expect(ids(moveProviderBlock(providers, ['c'], ['a']))).toBe('c a b d');
  });

  it('moves every enabled card of a server together', () => {
    const providers = layouts('a c1 c2 b c3 d c4!');
    expect(ids(moveProviderBlock(providers, [...server, 'c4'], ['d']))).toBe('a b d c1 c2 c3 c4');
    expect(ids(moveProviderBlock(providers, server, ['a']))).toBe('c1 c2 c3 a b d c4');
  });

  it('places a provider before or after a whole server', () => {
    const providers = layouts('a c1 c2 c3 b');
    expect(ids(moveProviderBlock(providers, ['a'], server))).toBe('c1 c2 c3 a b');
    expect(ids(moveProviderBlock(providers, ['b'], server))).toBe('a b c1 c2 c3');
  });

  it('refuses blocks with nothing enabled', () => {
    const providers = layouts('a b!');
    expect(moveProviderBlock(providers, ['b'], ['a'])).toBeNull();
    expect(moveProviderBlock(providers, ['a'], ['a'])).toBeNull();
  });
});

describe('isDashboardCard', () => {
  const catalog = new ProviderCatalogIndex({
    providers: ['codex', 'sub2api', 'cliproxyapi@codex'].map((id) => ({
      id,
      displayName: id,
      shortName: id,
      fallbackEnabled: false,
      localUsageSourceNote: null,
      links: [],
      metrics: [],
    })),
  });
  const [codex, sub2api, cliProxyApi] = layouts('codex sub2api cliproxyapi@codex');
  const viewState = { inactiveProviderIds: ['codex'] };

  it('hides inactive cards only in strict active-configuration mode', () => {
    expect(isDashboardCard(codex, {}, viewState, catalog)).toBe(false);
    expect(isDashboardCard(codex, { strictActiveConfiguration: false }, viewState, catalog)).toBe(
      true,
    );
    expect(isDashboardCard(sub2api, {}, viewState, catalog)).toBe(true);
  });

  it('hides disabled, unknown and unsaved CLIProxyAPI cards', () => {
    expect(isDashboardCard({ ...sub2api, enabled: false }, {}, {}, catalog)).toBe(false);
    expect(isDashboardCard({ ...sub2api, id: 'unknown' }, {}, {}, catalog)).toBe(false);
    expect(isDashboardCard({ ...cliProxyApi, detected: false }, {}, {}, catalog)).toBe(false);
    expect(isDashboardCard(cliProxyApi, {}, {}, catalog)).toBe(true);
  });
});
