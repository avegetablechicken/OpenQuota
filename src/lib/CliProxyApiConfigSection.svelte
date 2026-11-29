<script lang="ts">
  import { onMount, tick, type Snippet } from 'svelte';
  import {
    deleteCliProxyApiConfig,
    getCliProxyApiConfigState,
    saveCliProxyApiConfig,
  } from './backend';
  import Icon from './Icon.svelte';
  import ProviderIcon from './ProviderIcon.svelte';
  import { saveShortcut } from './saveShortcut';
  import {
    cliProxyApiHost,
    cliProxyApiLeadId,
    cliProxyApiServerName,
    parseCliProxyApiId,
    rememberCliProxyApiAddress,
  } from './cliProxyApi';
  import { cliProxyApiEditorChecks } from './cliProxyApiDraft';
  import type { CliProxyApiConfigOutcome, CliProxyApiConfigState } from './types';

  interface Props {
    /** Any card of the server; the connection is the whole server's. */
    providerId: string;
    /** The server's name, as the dashboard shows it. */
    name?: string;
    /** Called once the server is removed, with a warning when its cards could not follow. */
    onRemove?: (warning?: string) => void;
    children?: Snippet;
  }

  let { providerId, name, onRemove = () => {}, children }: Props = $props();

  const leadId = $derived(cliProxyApiLeadId(providerId));
  const serverName = $derived(
    name ?? cliProxyApiServerName(parseCliProxyApiId(providerId)?.server ?? 1),
  );
  const notConfigured: CliProxyApiConfigState = { configured: false, address: '' };
  let connectionState = $state<CliProxyApiConfigState>(notConfigured);
  let open = $state(false);
  let address = $state('');
  let managementKey = $state('');
  let revealKey = $state(false);
  let saving = $state(false);
  let confirmingRemoval = $state(false);
  let error = $state<string | null>(null);
  /** Set when a change was stored but its cards could not follow it. */
  let notice = $state<string | null>(null);
  let toggleButton = $state<HTMLButtonElement>();
  let removeButton = $state<HTMLButtonElement>();
  let removeCancelButton = $state<HTMLButtonElement>();

  const checks = $derived(
    cliProxyApiEditorChecks(connectionState, { address, managementKey }, saving),
  );

  function accept({ warning, ...state }: CliProxyApiConfigOutcome) {
    notice = warning ?? null;
    return state;
  }

  function errorMessage(cause: unknown, fallback: string) {
    if (typeof cause === 'string') return cause;
    if (cause instanceof Error && cause.message) return cause.message;
    return fallback;
  }

  function resetEditor(next = connectionState) {
    address = next.address;
    managementKey = '';
    revealKey = false;
    error = null;
  }

  function toggleEditor() {
    open = !open;
    resetEditor();
  }

  async function save() {
    if (!checks.canSave) return;
    const previous = connectionState;
    const submitted = { address: address.trim(), managementKey };
    saving = true;
    error = null;
    notice = null;
    try {
      connectionState = accept(await saveCliProxyApiConfig(leadId, submitted));
      rememberCliProxyApiAddress(leadId, connectionState.address);
      resetEditor(connectionState);
      open = false;
      await tick();
      toggleButton?.focus();
    } catch (cause) {
      // Nothing was stored: the saved connection stands and the draft stays for another try.
      connectionState = previous;
      error = errorMessage(cause, 'The CLIProxyAPI connection could not be saved.');
    } finally {
      managementKey = '';
      saving = false;
    }
  }

  async function removeServer() {
    if (saving) return;
    saving = true;
    error = null;
    notice = null;
    try {
      connectionState = accept(await deleteCliProxyApiConfig(leadId));
      rememberCliProxyApiAddress(leadId, '');
      resetEditor(connectionState);
      confirmingRemoval = false;
      open = false;
      // The removed server's cards usually close, so the warning goes to the next screen.
      onRemove(notice ?? undefined);
    } catch (cause) {
      error = errorMessage(cause, 'The CLIProxyAPI server could not be removed.');
    } finally {
      saving = false;
    }
  }

  async function requestRemoval() {
    confirmingRemoval = true;
    error = null;
    await tick();
    removeCancelButton?.focus();
  }

  async function cancelRemoval() {
    confirmingRemoval = false;
    await tick();
    removeButton?.focus();
  }

  function handleRemovalKeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || saving) return;
    event.preventDefault();
    event.stopPropagation();
    void cancelRemoval();
  }

  onMount(() => {
    const initialState = connectionState;
    void getCliProxyApiConfigState(leadId)
      .then((next) => {
        if (connectionState !== initialState) return;
        connectionState = next;
        rememberCliProxyApiAddress(leadId, next.configured ? next.address : '');
        if (next.configured || !open) resetEditor(next);
        // A server added but never saved opens its editor.
        if (!next.configured) open = true;
      })
      .catch((cause) => {
        if (connectionState !== initialState) return;
        error = errorMessage(cause, 'The CLIProxyAPI connection could not be read.');
        open = true;
      });
  });
</script>

<section class="cliproxyapi-config-section" aria-label="Server">
  <h2>Server</h2>
  <div class="cliproxyapi-config-card">
    <div class="cliproxyapi-config-summary">
      <ProviderIcon providerId={leadId} upstreamProvider={null} size={18} />
      <span>
        <b>{serverName}</b>
        <small
          >{connectionState.configured
            ? cliProxyApiHost(connectionState.address) || connectionState.address
            : 'Server address and management key'}</small
        >
      </span>
      <i class:missing={!connectionState.configured} aria-hidden="true"></i>
      <button bind:this={toggleButton} type="button" aria-expanded={open} onclick={toggleEditor}
        >{open ? 'Done' : connectionState.configured ? 'Edit' : 'Add'}</button
      >
    </div>

    {#if !open && error}
      <div class="config-error summary-error" role="alert">{error}</div>
    {:else if !open && notice}
      <div class="config-warning summary-error" role="status">{notice}</div>
    {/if}
    {#if open}
      <div class="cliproxyapi-config-editor">
        <p class="config-note intro">
          One server serves every upstream: its Codex, Claude, Antigravity and Grok cards share this
          connection.
        </p>
        <div class="config-group">
          <label class="config-row">
            <span>Address</span>
            <input
              type="url"
              bind:value={address}
              autocomplete="url"
              spellcheck="false"
              placeholder="http://127.0.0.1:8317"
              aria-label="CLIProxyAPI address"
              disabled={saving}
            />
          </label>
          <div class="config-row">
            <span>Management key</span>
            <div class="password-field">
              <input
                type={revealKey ? 'text' : 'password'}
                bind:value={managementKey}
                autocomplete="off"
                spellcheck="false"
                placeholder={checks.keepsSavedKey ? 'Unchanged' : 'remote-management.secret-key'}
                aria-label="CLIProxyAPI management key"
                disabled={saving}
              />
              <button
                type="button"
                aria-label={revealKey ? 'Hide management key' : 'Show management key'}
                onclick={() => (revealKey = !revealKey)}
              >
                <Icon name={revealKey ? 'eye-off' : 'eye'} size={15} />
              </button>
            </div>
          </div>
        </div>
        {#if checks.needsNewKey}
          <p class="config-note">A different server needs its own management key.</p>
        {/if}
        <div class="cliproxyapi-config-actions">
          <button
            class="primary"
            type="button"
            disabled={!checks.canSave}
            use:saveShortcut={checks.canSave}
            onclick={() => void save()}>{saving ? 'Saving…' : 'Save'}</button
          >
        </div>
        {#if error}<div class="config-error" role="alert">{error}</div>
        {:else if notice}<div class="config-warning" role="status">{notice}</div>{/if}
      </div>
    {/if}
  </div>
</section>

{@render children?.()}

<section class="cliproxyapi-server-actions" aria-label="CLIProxyAPI Server">
  <button
    bind:this={removeButton}
    class="remove-item-row"
    type="button"
    disabled={saving || confirmingRemoval}
    onclick={() => void requestRemoval()}
  >
    Remove Server
  </button>

  {#if confirmingRemoval}
    <div
      class="remove-item-confirm"
      role="group"
      aria-labelledby="remove-cliproxyapi-title"
      aria-describedby="remove-cliproxyapi-message"
    >
      <strong id="remove-cliproxyapi-title">Remove this server?</strong>
      <span id="remove-cliproxyapi-message"
        >{connectionState.configured
          ? 'Its management key and the cards of all its upstreams will be removed.'
          : 'This empty server will be removed.'}</span
      >
      <div>
        <button
          bind:this={removeCancelButton}
          type="button"
          disabled={saving}
          onkeydown={handleRemovalKeydown}
          onclick={() => void cancelRemoval()}>Cancel</button
        >
        <button
          class="destructive"
          type="button"
          disabled={saving}
          onkeydown={handleRemovalKeydown}
          onclick={() => void removeServer()}>{saving ? 'Removing…' : 'Remove'}</button
        >
      </div>
    </div>
  {/if}
</section>

<style>
  .cliproxyapi-config-section {
    margin-bottom: 14px;
  }

  .cliproxyapi-config-section h2 {
    margin: 0 8px 5px;
    color: var(--secondary);
    font-size: 11px;
    font-weight: 600;
  }

  .cliproxyapi-config-card {
    overflow: hidden;
    border-radius: 12px;
    background: var(--card);
  }

  .cliproxyapi-config-summary {
    display: flex;
    min-height: 42px;
    align-items: center;
    gap: 10px;
    padding: 8px 12px;
  }

  .cliproxyapi-config-summary > span {
    display: flex;
    min-width: 0;
    flex: 1;
    flex-direction: column;
  }

  .cliproxyapi-config-summary b {
    overflow: hidden;
    font-size: 13px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .cliproxyapi-config-summary small {
    overflow: hidden;
    color: var(--secondary);
    font-size: 10px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .cliproxyapi-config-summary i {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: #34c759;
  }

  .cliproxyapi-config-summary i.missing {
    background: var(--meter-critical);
  }

  .cliproxyapi-config-summary > button,
  .cliproxyapi-config-actions button,
  .remove-item-confirm button {
    padding: 4px 8px;
    border: 0;
    border-radius: 6px;
    color: var(--text);
    background: var(--button-hover);
    font-size: 10px;
  }

  .cliproxyapi-config-actions button,
  .remove-item-confirm button {
    min-height: 26px;
    padding: 5px 10px;
  }

  .cliproxyapi-config-editor {
    display: grid;
    padding: 3px 14px 8px 12px;
    border-top: 1px solid var(--separator);
  }

  .config-group {
    padding-block: 3px;
    border-bottom: 1px solid var(--separator);
  }

  .config-row {
    display: grid;
    grid-template-columns: minmax(min-content, 6.25rem) minmax(0, 1fr);
    min-height: 29px;
    justify-items: end;
    align-items: center;
    column-gap: 6px;
    font-size: 12px;
  }

  .config-row > span {
    justify-self: start;
  }

  .config-note {
    margin: 0;
    padding-block: 1px 2px;
    overflow-wrap: anywhere;
    color: var(--secondary);
    font-size: 10px;
    line-height: 13px;
    text-align: right;
  }

  .cliproxyapi-config-editor input:not([type='checkbox']) {
    box-sizing: border-box;
    width: 100%;
    min-width: 0;
    height: 25px;
    border: 1px solid var(--separator);
    border-radius: 7px;
    outline: none;
    padding: 4px 8px;
    color: var(--text);
    background: var(--control);
    font: inherit;
    font-size: 11px;
  }

  .cliproxyapi-config-editor input:not([type='checkbox']):disabled {
    opacity: 1;
    border-color: transparent;
    color: var(--secondary);
    -webkit-text-fill-color: var(--secondary);
    background: transparent;
    text-align: right;
  }

  .cliproxyapi-config-editor input:focus {
    border-color: var(--meter-fill);
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--meter-fill) 20%, transparent);
  }

  .password-field {
    position: relative;
    width: 100%;
  }

  .password-field input:not([type='checkbox']) {
    padding-right: 30px;
  }

  .password-field button {
    position: absolute;
    top: 1px;
    right: 1px;
    display: grid;
    bottom: 1px;
    width: 26px;
    place-items: center;
    border: 0;
    color: var(--secondary);
    background: transparent;
  }

  .cliproxyapi-config-actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
    padding-top: 3px;
  }

  .cliproxyapi-config-actions .primary {
    min-width: 56px;
    padding-inline: 12px;
    color: white;
    background: var(--meter-fill);
    font-weight: 600;
  }

  .cliproxyapi-config-actions button:disabled:disabled,
  .remove-item-confirm button:disabled,
  .remove-item-row:disabled {
    opacity: 0.5;
  }

  .remove-item-confirm {
    display: grid;
    gap: 6px;
    border-radius: 8px;
    padding: 9px;
    background: color-mix(in srgb, var(--meter-critical) 8%, transparent);
    font-size: 10px;
  }

  .remove-item-confirm span {
    color: var(--secondary);
    line-height: 14px;
  }

  .remove-item-confirm > div {
    display: flex;
    gap: 7px;
  }

  .remove-item-confirm .destructive {
    color: var(--tray);
    background: var(--error);
    font-weight: 600;
  }

  .cliproxyapi-server-actions {
    margin-bottom: 14px;
  }

  .remove-item-row {
    display: block;
    width: 100%;
    min-height: 42px;
    padding: 8px 12px;
    border: 0;
    border-radius: 12px;
    color: var(--error);
    background: var(--card);
    font-size: 13px;
    font-weight: 600;
    text-align: center;
  }

  .remove-item-row:hover:not(:disabled) {
    background: var(--card-hover);
  }

  .remove-item-confirm {
    margin-top: 6px;
  }

  .config-error,
  .config-warning {
    color: var(--error);
    font-size: 10px;
    line-height: 14px;
  }

  /* An incomplete change: placed like an error, in the quieter colour of a note. */
  .config-warning {
    overflow-wrap: anywhere;
    color: var(--secondary);
  }

  .cliproxyapi-config-editor > .config-note,
  .cliproxyapi-config-editor > .config-error,
  .cliproxyapi-config-editor > .config-warning {
    margin-top: 5px;
  }

  .config-note.intro {
    padding-top: 6px;
    text-align: left;
  }

  .summary-error {
    padding: 0 12px 10px 40px;
  }
</style>
