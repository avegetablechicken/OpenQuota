import { describe, expect, it } from 'vitest';
import {
  addableCliProxyApiServer,
  cliProxyApiAccountName,
  cliProxyApiCardName,
  cliProxyApiLeadId,
  cliProxyApiProviderId,
  cliProxyApiServerName,
  cliProxyApiServerScreen,
  cliProxyApiServerSubtitle,
  cliProxyApiServers,
  cliProxyApiUpstreamSubtitle,
  connectionAccountName,
  parseCliProxyApiId,
  parseCliProxyApiServerScreen,
} from './cliProxyApi';
import { cliProxyApiEditorChecks, cliProxyApiServerRoot } from './cliProxyApiDraft';
import { providerCatalog } from '../test/appFixtures';
import { ProviderCatalogIndex } from './metrics';
import type { ProviderLayout, ProviderSnapshot } from './types';

function layout(id: string, enabled = false, detected = false): ProviderLayout {
  return { id, enabled, detected, expanded: false, metrics: [] };
}

function snapshot(accounts: number | undefined): ProviderSnapshot {
  return {
    providerId: 'cliproxyapi@codex',
    plan: null,
    quotas: [],
    valueMetrics: [],
    statusMetrics: [],
    notices: [],
    usageHistories: { account: {} } as ProviderSnapshot['usageHistories'],
    warnings: [],
    refreshedAt: '2026-11-29T00:00:00Z',
    accounts:
      accounts === undefined
        ? undefined
        : Array.from({ length: accounts }, (_, index) => ({
            id: `${index}`,
            name: `CLIProxyAPI · Codex · ${index}`,
            snapshot: {} as ProviderSnapshot,
          })),
  };
}

const allSlots = [1, 2, 3, 4].flatMap((server) =>
  (['codex', 'claude', 'antigravity', 'grok'] as const).map((upstream) =>
    layout(cliProxyApiProviderId(server, upstream)),
  ),
);

describe('CLIProxyAPI cards', () => {
  it('names each server upstream card as the backend does', () => {
    expect(cliProxyApiProviderId(1, 'codex')).toBe('cliproxyapi@codex');
    expect(cliProxyApiProviderId(3, 'grok')).toBe('cliproxyapi@grok-3');
    expect(parseCliProxyApiId('cliproxyapi@antigravity-2')).toEqual({
      server: 2,
      upstream: 'antigravity',
    });
    for (const other of [
      'cliproxyapi',
      'cliproxyapi@codex-1',
      'cliproxyapi@codex-5',
      'cliproxyapi@gemini',
      'sub2api@2',
    ]) {
      expect(parseCliProxyApiId(other)).toBeNull();
    }
    expect(cliProxyApiLeadId('cliproxyapi@grok-2')).toBe('cliproxyapi@codex-2');
    expect(cliProxyApiLeadId('sub2api@2')).toBe('sub2api@2');
  });

  it('names a server once, under its first card, and its upstream cards after it', () => {
    const names = { 'cliproxyapi@codex-2': ' Office ', 'cliproxyapi@claude': 'Ignored' };
    expect(cliProxyApiServerName(1, names)).toBe('CLIProxyAPI');
    expect(cliProxyApiServerName(2, names)).toBe('Office');
    expect(cliProxyApiCardName('cliproxyapi@claude', names)).toBe('CLIProxyAPI · Claude');
    expect(cliProxyApiCardName('cliproxyapi@grok-2', names)).toBe('Office · Grok');
    expect(cliProxyApiCardName('codex', names)).toBeNull();
    const catalog = new ProviderCatalogIndex(providerCatalog);
    expect(catalog.resolvedDisplayName('cliproxyapi@codex-2', names)).toBe('Office · Codex');
    expect(catalog.configurationDisplayName('cliproxyapi@claude', names)).toBe(
      'CLIProxyAPI · Claude',
    );
  });

  it('strips the server and upstream from account names, keeping Sub2API rules', () => {
    expect(cliProxyApiAccountName('CLIProxyAPI · Grok · x@example.test')).toBe('x@example.test');
    expect(connectionAccountName('CLIProxyAPI · Claude · Work')).toBe('Work');
    expect(connectionAccountName('Sub2API · Codex · Team')).toBe('Team');
    expect(connectionAccountName('Plain')).toBe('Plain');
  });

  it('lists each saved server once and offers the first server slot not saved', () => {
    const providers = allSlots.map((provider) =>
      provider.id.endsWith('-2') || provider.id === 'cliproxyapi@codex'
        ? { ...provider, detected: false, enabled: true }
        : provider.id.startsWith('cliproxyapi@') && provider.id.endsWith('-3')
          ? { ...provider, detected: true }
          : provider,
    );
    // An enabled card of a server never saved is not a server.
    expect(
      cliProxyApiServers(providers).map((server) => [
        server.server,
        server.leadId,
        server.cards.map((card) => card.id),
      ]),
    ).toEqual([
      [
        3,
        'cliproxyapi@codex-3',
        [
          'cliproxyapi@codex-3',
          'cliproxyapi@claude-3',
          'cliproxyapi@antigravity-3',
          'cliproxyapi@grok-3',
        ],
      ],
    ]);

    const known = () => true;
    expect(addableCliProxyApiServer(providers, known)).toBe(1);
    const firstSaved = allSlots.map((provider) =>
      provider.id === 'cliproxyapi@grok' ? { ...provider, detected: true } : provider,
    );
    expect(addableCliProxyApiServer(firstSaved, known)).toBe(2);
    const allSaved = allSlots.map((provider) => ({ ...provider, detected: true }));
    expect(addableCliProxyApiServer(allSaved, known)).toBeUndefined();
    expect(addableCliProxyApiServer(allSlots, () => false)).toBeUndefined();

    expect(cliProxyApiServerScreen(2)).toBe('cliproxyapi:2');
    expect(parseCliProxyApiServerScreen('cliproxyapi:2')).toBe(2);
    for (const other of [
      'cliproxyapi:0',
      'cliproxyapi:5',
      'provider:cliproxyapi@codex',
      'customize',
    ]) {
      expect(parseCliProxyApiServerScreen(other)).toBeNull();
    }
  });

  it('says when credentials are missing in a warning tone, for an upstream and a server', () => {
    expect(cliProxyApiUpstreamSubtitle(snapshot(0))).toEqual({
      text: 'No enabled credentials',
      tone: 'warning',
    });
    expect(cliProxyApiUpstreamSubtitle(snapshot(1))).toEqual({ text: '1 credential' });
    expect(cliProxyApiUpstreamSubtitle(snapshot(3))).toEqual({ text: '3 credentials' });
    expect(cliProxyApiUpstreamSubtitle(undefined)).toEqual({ text: 'Not refreshed yet' });

    const host = '127.0.0.1:8317';
    expect(
      cliProxyApiServerSubtitle(host, [snapshot(2), snapshot(0), snapshot(1), snapshot(0)]),
    ).toEqual({
      text: '127.0.0.1:8317 · 3 credentials',
      tone: undefined,
    });
    expect(cliProxyApiServerSubtitle(host, [snapshot(0), snapshot(0)])).toEqual({
      text: '127.0.0.1:8317 · No enabled credentials',
      tone: 'warning',
    });
    // Until every card listed its credentials, only the host is known.
    expect(cliProxyApiServerSubtitle(host, [snapshot(2), undefined])).toEqual({ text: host });
    expect(cliProxyApiServerSubtitle('', [])).toEqual({ text: 'CLIProxyAPI server' });
  });
});

describe('CLIProxyAPI connection editor', () => {
  it('normalizes every address form to the server root as the backend does', () => {
    for (const typed of [
      'http://127.0.0.1:8317',
      'http://127.0.0.1:8317/',
      'http://127.0.0.1:8317/v8/management',
      'http://127.0.0.1:8317/v0/management/',
      'http://127.0.0.1:8317/v1',
      'http://127.0.0.1:8317/v1beta?x=1',
    ]) {
      expect(cliProxyApiServerRoot(typed)).toBe('http://127.0.0.1:8317');
    }
    expect(cliProxyApiServerRoot('https://proxy.example.test/cpa/v1')).toBe(
      'https://proxy.example.test/cpa',
    );
    for (const invalid of ['', '127.0.0.1:8317', 'ftp://host', 'http://user:pass@host']) {
      expect(cliProxyApiServerRoot(invalid)).toBeNull();
    }
  });

  it('keeps the saved key only for the same server', () => {
    const saved = { configured: true, address: 'http://127.0.0.1:8317' };
    expect(
      cliProxyApiEditorChecks(
        saved,
        { address: 'http://127.0.0.1:8317/v1', managementKey: '' },
        false,
      ),
    ).toEqual({ keepsSavedKey: true, needsNewKey: false, canSave: true });
    expect(
      cliProxyApiEditorChecks(saved, { address: 'http://10.0.0.2:8317', managementKey: '' }, false),
    ).toEqual({ keepsSavedKey: false, needsNewKey: true, canSave: false });
    expect(
      cliProxyApiEditorChecks(saved, { address: 'http://10.0.0.2:8317', managementKey: 'k' }, false)
        .canSave,
    ).toBe(true);
    const empty = { configured: false, address: '' };
    expect(
      cliProxyApiEditorChecks(empty, { address: 'http://h:1', managementKey: '' }, false),
    ).toEqual({ keepsSavedKey: false, needsNewKey: false, canSave: false });
    expect(
      cliProxyApiEditorChecks(empty, { address: 'http://h:1', managementKey: 'k' }, true).canSave,
    ).toBe(false);
  });
});
