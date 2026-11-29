import { writable } from 'svelte/store';
import { sub2ApiUpstreamAccountName } from './sub2ApiUpstreams';
import type { ProviderLayout, ProviderSnapshot, Sub2ApiUpstream } from './types';

/** Each CLIProxyAPI server shows one card per upstream, in this order. */
export const cliProxyApiUpstreams: Sub2ApiUpstream[] = ['codex', 'claude', 'antigravity', 'grok'];
const SERVER_SLOTS = 4;
const upstreamLabels: Record<Sub2ApiUpstream, string> = {
  codex: 'Codex',
  claude: 'Claude',
  antigravity: 'Antigravity',
  grok: 'Grok',
};

export interface CliProxyApiCard {
  /** The server slot, from 1. */
  server: number;
  upstream: Sub2ApiUpstream;
}

/** The card of `upstream` on server `server`: `cliproxyapi@codex`, `cliproxyapi@codex-2`, … */
export function cliProxyApiProviderId(server: number, upstream: Sub2ApiUpstream) {
  return server <= 1 ? `cliproxyapi@${upstream}` : `cliproxyapi@${upstream}-${server}`;
}

/** The server and upstream a CLIProxyAPI card's id names, or null for another provider. */
export function parseCliProxyApiId(providerId: string): CliProxyApiCard | null {
  const match = providerId.match(/^cliproxyapi@(codex|claude|antigravity|grok)(?:-([2-9]\d*))?$/);
  if (!match) return null;
  const server = match[2] ? Number(match[2]) : 1;
  if (server > SERVER_SLOTS) return null;
  return { server, upstream: match[1] as Sub2ApiUpstream };
}

export function isCliProxyApiProvider(providerId: string) {
  return parseCliProxyApiId(providerId) !== null;
}

/** The card whose connection editor and proxy stand for its whole server. */
export function cliProxyApiLeadId(providerId: string) {
  const card = parseCliProxyApiId(providerId);
  return card ? cliProxyApiProviderId(card.server, 'codex') : providerId;
}

/** A server's name: the one given to it, saved under its lead card, or `CLIProxyAPI 2`. */
export function cliProxyApiServerName(server: number, providerNames?: Record<string, string>) {
  const custom = providerNames?.[cliProxyApiProviderId(server, 'codex')]?.trim();
  if (custom) return custom;
  return server <= 1 ? 'CLIProxyAPI' : `CLIProxyAPI ${server}`;
}

/** An upstream card's name: its server's, then its upstream: `Home · Codex`. */
export function cliProxyApiCardName(
  providerId: string,
  providerNames?: Record<string, string>,
): string | null {
  const card = parseCliProxyApiId(providerId);
  if (!card) return null;
  const server = cliProxyApiServerName(card.server, providerNames);
  return `${server} · ${cliProxyApiUpstreamLabel(card.upstream)}`;
}

export function cliProxyApiUpstreamLabel(upstream: Sub2ApiUpstream) {
  return upstreamLabels[upstream];
}

/** A credential's own name within its card's account name. */
export function cliProxyApiAccountName(name: string) {
  return name.replace(/^CLIProxyAPI · (?:Codex|Claude|Antigravity|Grok) · /, '');
}

/** An upstream account's own name within any connection card's account name. */
export function connectionAccountName(name: string) {
  return cliProxyApiAccountName(sub2ApiUpstreamAccountName(name));
}

/** Each server's address, by its lead card, as its connection last reported it. */
export const cliProxyApiAddresses = writable<Record<string, string>>({});

export function rememberCliProxyApiAddress(providerId: string, address: string) {
  const lead = cliProxyApiLeadId(providerId);
  cliProxyApiAddresses.update((current) => {
    const next = { ...current };
    if (address) next[lead] = address;
    else delete next[lead];
    return next;
  });
}

/** The host a server's address names, for its labels. */
export function cliProxyApiHost(address: string | undefined) {
  if (!address) return '';
  try {
    return new URL(address).host;
  } catch {
    return '';
  }
}

/** The screen of a CLIProxyAPI server: its connection and its upstreams' cards. */
export type CliProxyApiServerScreen = `cliproxyapi:${number}`;

export function cliProxyApiServerScreen(server: number): CliProxyApiServerScreen {
  return `cliproxyapi:${server}`;
}

/** The server a screen shows, or null for another screen. */
export function parseCliProxyApiServerScreen(screen: string): number | null {
  const match = screen.match(/^cliproxyapi:([1-9]\d*)$/);
  const server = match ? Number(match[1]) : 0;
  return server >= 1 && server <= SERVER_SLOTS ? server : null;
}

export interface CliProxyApiServer {
  server: number;
  leadId: string;
  /** The server's cards in upstream order; a saved server has all four. */
  cards: ProviderLayout[];
}

/** Every saved server: one whose cards a saved connection detected. */
export function cliProxyApiServers(providers: ProviderLayout[]): CliProxyApiServer[] {
  const servers: CliProxyApiServer[] = [];
  for (let server = 1; server <= SERVER_SLOTS; server += 1) {
    const cards = cliProxyApiUpstreams
      .map((upstream) =>
        providers.find((provider) => provider.id === cliProxyApiProviderId(server, upstream)),
      )
      .filter((card): card is ProviderLayout => Boolean(card?.detected));
    if (cards.length > 0) {
      servers.push({ server, leadId: cliProxyApiProviderId(server, 'codex'), cards });
    }
  }
  return servers;
}

/** The first server slot with no saved connection, which Add opens. */
export function addableCliProxyApiServer(
  providers: ProviderLayout[],
  known: (providerId: string) => boolean,
): number | undefined {
  for (let server = 1; server <= SERVER_SLOTS; server += 1) {
    const cards = cliProxyApiUpstreams.map((upstream) =>
      providers.find((provider) => provider.id === cliProxyApiProviderId(server, upstream)),
    );
    if (cards.some((card) => !card || !known(card.id))) continue;
    if (cards.every((card) => card && !card.detected)) return server;
  }
  return undefined;
}

export interface CardSubtitle {
  text: string;
  /** Worth a look, not an alarm. */
  tone?: 'warning';
}

/** An upstream's line on its server's screen: its credentials, once a refresh listed them. */
export function cliProxyApiUpstreamSubtitle(
  snapshot: ProviderSnapshot | null | undefined,
): CardSubtitle {
  const accounts = snapshot?.accounts;
  if (!accounts) return { text: 'Not refreshed yet' };
  if (accounts.length === 0) return { text: 'No enabled credentials', tone: 'warning' };
  return { text: accounts.length === 1 ? '1 credential' : `${accounts.length} credentials` };
}

/** A server's line in Customize: its host, and its credentials once every card listed them. */
export function cliProxyApiServerSubtitle(
  host: string,
  snapshots: Array<ProviderSnapshot | null | undefined>,
): CardSubtitle {
  const listed = snapshots.map((snapshot) => snapshot?.accounts);
  if (listed.length === 0 || listed.some((accounts) => !accounts)) {
    return { text: host || 'CLIProxyAPI server' };
  }
  const total = listed.reduce((sum, accounts) => sum + (accounts?.length ?? 0), 0);
  const credentials =
    total === 0 ? 'No enabled credentials' : total === 1 ? '1 credential' : `${total} credentials`;
  return {
    text: [host, credentials].filter(Boolean).join(' · '),
    tone: total === 0 ? 'warning' : undefined,
  };
}
