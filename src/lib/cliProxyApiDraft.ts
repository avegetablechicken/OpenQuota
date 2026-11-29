import type { CliProxyApiConfigState } from './types';

/** What a CLIProxyAPI address may end in: the management API's root or a gateway's. */
const ADDRESS_SUFFIXES = ['/v8/management', '/v0/management', '/v1beta', '/v1'];

/** The server root an address names, as the backend normalizes it; null when it is no address. */
export function cliProxyApiServerRoot(value: string): string | null {
  let url: URL;
  try {
    url = new URL(value.trim());
  } catch {
    return null;
  }
  if (!['http:', 'https:'].includes(url.protocol) || !url.hostname || url.username || url.password)
    return null;
  let path = url.pathname.replace(/\/+$/, '');
  const suffix = ADDRESS_SUFFIXES.find((candidate) => path.endsWith(candidate));
  if (suffix) path = path.slice(0, -suffix.length);
  return `${url.protocol}//${url.host}${path}`;
}

export interface CliProxyApiDraft {
  address: string;
  managementKey: string;
}

export interface CliProxyApiEditorChecks {
  /** A blank key keeps the saved one: the address names the saved server. */
  keepsSavedKey: boolean;
  /** The address names another server, whose key must be entered. */
  needsNewKey: boolean;
  canSave: boolean;
}

export function cliProxyApiEditorChecks(
  saved: CliProxyApiConfigState,
  draft: CliProxyApiDraft,
  saving: boolean,
): CliProxyApiEditorChecks {
  const root = cliProxyApiServerRoot(draft.address);
  const enteredKey = draft.managementKey.trim().length > 0;
  const sameServer =
    saved.configured && root !== null && root === cliProxyApiServerRoot(saved.address);
  return {
    keepsSavedKey: sameServer,
    needsNewKey: saved.configured && root !== null && !sameServer && !enteredKey,
    canSave: !saving && root !== null && (enteredKey || sameServer),
  };
}
