<script lang="ts">
  import { getContext, onMount } from 'svelte';
  import { flip } from 'svelte/animate';
  import { getCliProxyApiConfigState, getSub2ApiConfigState } from './backend';
  import type { AppSettings, MetricPolicy, ProviderLayout, ProviderSnapshot } from './types';
  import type { ProviderCatalogIndex } from './metrics';
  import Icon from './Icon.svelte';
  import ProviderIcon from './ProviderIcon.svelte';
  import { reorderFlip } from './motion';
  import { pointerReorder } from './pointerReorder';
  import { policyShows } from './metricPolicy';
  import { moveProviderBlock } from './providerOrder';
  import { below, popupMenu } from './nativeMenu';
  import {
    forgetSub2ApiEndpoint,
    rememberSub2ApiEndpoint,
    sub2ApiEndpoints,
    sub2ApiSnapshotContext,
    sub2ApiUpstreamLabel,
    sub2ApiUpstreams,
  } from './sub2ApiUpstreams';
  import {
    addableCliProxyApiServer,
    cliProxyApiAddresses,
    cliProxyApiHost,
    cliProxyApiServerName,
    cliProxyApiServerScreen,
    cliProxyApiServers,
    cliProxyApiServerSubtitle,
    isCliProxyApiProvider,
    rememberCliProxyApiAddress,
    type CliProxyApiServer,
  } from './cliProxyApi';

  interface Props {
    settings: AppSettings;
    catalog: ProviderCatalogIndex;
    metricPolicies: Record<string, MetricPolicy>;
    onOpen: (providerId: string) => void;
    /** Opens a CLIProxyAPI server's screen; Add opens a server slot not saved yet. */
    onOpenServer?: (server: number) => void;
    onChange: (settings: AppSettings) => void;
    onReorderStart: () => void;
    onReorderEnd: (moved: boolean, cancelled?: boolean) => void;
    onSettings: () => void;
    reducedMotion: boolean;
  }
  let {
    settings,
    catalog,
    metricPolicies,
    onOpen,
    onOpenServer = () => {},
    onChange,
    onReorderStart,
    onReorderEnd,
    onSettings,
    reducedMotion,
  }: Props = $props();
  const providerListName = (id: string) =>
    catalog.configurationDisplayName(id, settings.providerNames, $sub2ApiUpstreams[id]);
  const visibleProviders = $derived(
    settings.providers.filter(
      (provider) =>
        catalog.provider(provider.id) &&
        // A CLIProxyAPI server is listed once, not as its upstreams' cards.
        !isCliProxyApiProvider(provider.id) &&
        (!catalog.supportsConnectionConfiguration(provider.id) ||
          provider.enabled ||
          provider.detected),
    ),
  );
  const snapshotFor = getContext<((id: string) => ProviderSnapshot | null | undefined) | undefined>(
    sub2ApiSnapshotContext,
  );
  const servers = $derived(
    cliProxyApiServers(
      settings.providers.filter((provider) => Boolean(catalog.provider(provider.id))),
    ),
  );
  function serverSubtitle(server: CliProxyApiServer) {
    return cliProxyApiServerSubtitle(
      cliProxyApiHost($cliProxyApiAddresses[server.leadId]),
      server.cards.map((card) => snapshotFor?.(card.id)),
    );
  }
  function setServerEnabled(server: CliProxyApiServer, enabled: boolean) {
    const cards = new Set(server.cards.map((card) => card.id));
    onChange({
      ...settings,
      providers: settings.providers.map((provider) =>
        cards.has(provider.id) ? { ...provider, enabled } : provider,
      ),
    });
  }
  function providerListSubtitle(provider: ProviderLayout) {
    if (catalog.supportsConnectionConfiguration(provider.id)) {
      const upstream = $sub2ApiUpstreams[provider.id];
      const endpoint = $sub2ApiEndpoints[provider.id];
      if (!upstream || !endpoint) return 'Not configured';
      if (upstream === 'subscription') return `User subscription · ${endpoint}`;
      return `${sub2ApiUpstreamLabel(upstream)} relay · ${endpoint}`;
    }
    return `${availableMetricCount(provider)} metrics`;
  }
  /** One row of the list: a provider, or a CLIProxyAPI server standing for all its cards. */
  interface ListRow {
    /** Reorder id: the provider's id, or the server's screen. */
    key: string;
    provider?: ProviderLayout;
    server?: CliProxyApiServer;
    name: string;
    enabled: boolean;
    /** The providers a drag of the row moves together. */
    ids: string[];
    /** Where the row sits among the settings' providers. */
    order: number;
  }
  const settingsOrder = $derived(
    new Map(settings.providers.map((provider, index) => [provider.id, index])),
  );
  function providerRow(provider: ProviderLayout): ListRow {
    return {
      key: provider.id,
      provider,
      name: providerListName(provider.id),
      enabled: provider.enabled,
      ids: [provider.id],
      order: settingsOrder.get(provider.id) ?? 0,
    };
  }
  function serverRow(server: CliProxyApiServer): ListRow {
    const ids = server.cards.map((card) => card.id);
    return {
      key: cliProxyApiServerScreen(server.server),
      server,
      name: cliProxyApiServerName(server.server, settings.providerNames),
      enabled: server.cards.some((card) => card.enabled),
      ids,
      order: Math.min(...ids.map((id) => settingsOrder.get(id) ?? 0)),
    };
  }
  const providerGroups = $derived([
    {
      id: 'providers',
      title: 'Providers',
      rows: visibleProviders
        .filter((provider) => !catalog.supportsConnectionConfiguration(provider.id))
        .map(providerRow),
    },
    {
      id: 'self-hostable',
      title: 'Self-hostable providers',
      // Sub2API items and CLIProxyAPI servers share one order, as their cards do.
      rows: [
        ...visibleProviders
          .filter((provider) => catalog.supportsConnectionConfiguration(provider.id))
          .map(providerRow),
        ...servers.map(serverRow),
      ].sort((left, right) => left.order - right.order),
    },
  ]);
  function availableMetricCount(provider: ProviderLayout) {
    return provider.metrics.filter((metric) => policyShows(metricPolicies[provider.id], metric.id))
      .length;
  }
  const addableProvider = $derived(
    settings.providers.find(
      (provider) =>
        catalog.provider(provider.id) &&
        catalog.supportsConnectionConfiguration(provider.id) &&
        !isCliProxyApiProvider(provider.id) &&
        !provider.enabled &&
        !provider.detected,
    ),
  );
  const addableServer = $derived(
    addableCliProxyApiServer(settings.providers, (id) => Boolean(catalog.provider(id))),
  );
  function updateProvider(provider: ProviderLayout) {
    onChange({
      ...settings,
      providers: settings.providers.map((item) => (item.id === provider.id ? provider : item)),
    });
  }
  function addProvider(provider: ProviderLayout) {
    updateProvider({ ...provider, enabled: true });
    onOpen(provider.id);
  }
  function reorder(draggedKey: string, targetKey: string) {
    if (draggedKey === targetKey) return;
    const rows = providerGroups.flatMap((group) => group.rows);
    const dragged = rows.find((row) => row.key === draggedKey);
    const target = rows.find((row) => row.key === targetKey);
    if (!dragged || !target) return;
    const providers = moveProviderBlock(settings.providers, dragged.ids, target.ids);
    if (providers) onChange({ ...settings, providers });
  }
  const canAdd = $derived(Boolean(addableProvider) || addableServer !== undefined);
  /** One Add row for every kind of self-hostable provider; it asks which when both can be added. */
  function add(button: HTMLButtonElement) {
    const sub2Api = addableProvider;
    const server = addableServer;
    if (sub2Api && server !== undefined) {
      void popupMenu(
        [
          { text: 'Sub2API', action: () => addProvider(sub2Api) },
          { text: 'CLIProxyAPI', action: () => onOpenServer(server) },
        ],
        below(button),
      ).catch(() => undefined);
    } else if (sub2Api) addProvider(sub2Api);
    else if (server !== undefined) onOpenServer(server);
  }
  onMount(() => {
    for (const server of servers) {
      if ($cliProxyApiAddresses[server.leadId]) continue;
      void getCliProxyApiConfigState(server.leadId)
        .then((state) =>
          rememberCliProxyApiAddress(server.leadId, state.configured ? state.address : ''),
        )
        .catch(() => undefined);
    }
    for (const provider of visibleProviders) {
      if (!catalog.supportsConnectionConfiguration(provider.id)) continue;
      // Read the saved connection when either the backend Track (e.g. a legacy marker
      // on a disabled slot) or the cached endpoint label is still missing.
      const hasTrack = Boolean(
        $sub2ApiUpstreams[provider.id] ?? metricPolicies[provider.id]?.track,
      );
      if (hasTrack && $sub2ApiEndpoints[provider.id]) continue;
      void getSub2ApiConfigState(provider.id)
        .then((state) => {
          if (state.configured) rememberSub2ApiEndpoint(provider.id, state.baseUrl);
          else forgetSub2ApiEndpoint(provider.id);
        })
        .catch(() => undefined);
    }
  });
</script>

<section class="screen customize-screen" aria-label="Customize">
  {#each providerGroups as group (group.id)}
    {#if group.rows.length > 0 || (group.id === 'self-hostable' && canAdd)}
      <div class="customize-group" role="group" aria-labelledby={`customize-group-${group.id}`}>
        <h2 id={`customize-group-${group.id}`}>{group.title}</h2>
        <div class="customize-list" role="list">
          {#each group.rows as row (row.key)}
            <div
              role="listitem"
              class:inactive={!row.enabled}
              class="provider-list-row"
              data-reorder-group={row.enabled ? `customize-${group.id}` : undefined}
              data-reorder-id={row.enabled ? row.key : undefined}
              use:pointerReorder={{
                id: row.key,
                group: `customize-${group.id}`,
                label: row.name,
                disabled: !row.enabled,
                gripOnly: true,
                touchGripOnly: true,
                onReorder: (targetId) => reorder(row.key, targetId),
                onStart: onReorderStart,
                onEnd: onReorderEnd,
              }}
              animate:flip={reorderFlip(reducedMotion)}
            >
              <span
                class="reorder-grip"
                data-reorder-handle
                data-reorder-touch-handle
                role="button"
                tabindex={row.enabled ? 0 : undefined}
                aria-label={`Move ${row.name}`}
                aria-describedby="reorder-instructions"
                aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"
                ><Icon name="grip-lines" size={16} strokeWidth={2} /></span
              >
              {#if row.provider}
                {@const provider = row.provider}
                <button class="provider-list-main" type="button" onclick={() => onOpen(provider.id)}
                  ><ProviderIcon providerId={provider.id} /><span
                    ><b>{row.name}</b><small>{providerListSubtitle(provider)}</small></span
                  ></button
                >
                <label class="switch"
                  ><input
                    aria-label={`Enable ${provider.id}`}
                    type="checkbox"
                    checked={provider.enabled}
                    onchange={(event) =>
                      updateProvider({ ...provider, enabled: event.currentTarget.checked })}
                  /><span></span></label
                >
                <button
                  class="chevron"
                  type="button"
                  aria-label={`Customize ${provider.id}`}
                  onclick={() => onOpen(provider.id)}
                  ><Icon name="chevron-right" size={13} strokeWidth={2.2} /></button
                >
              {:else if row.server}
                {@const server = row.server}
                {@const subtitle = serverSubtitle(server)}
                <button
                  class="provider-list-main"
                  type="button"
                  onclick={() => onOpenServer(server.server)}
                  ><ProviderIcon providerId={server.leadId} upstreamProvider={null} /><span
                    ><b>{row.name}</b><small
                      >{#if subtitle.tone === 'warning'}<i class="attention-dot" aria-hidden="true"
                        ></i>{/if}{subtitle.text}</small
                    ></span
                  ></button
                >
                <label class="switch"
                  ><input
                    aria-label={`Show ${row.name}`}
                    type="checkbox"
                    checked={row.enabled}
                    onchange={(event) => setServerEnabled(server, event.currentTarget.checked)}
                  /><span></span></label
                >
                <button
                  class="chevron"
                  type="button"
                  aria-label={`Customize ${row.name}`}
                  onclick={() => onOpenServer(server.server)}
                  ><Icon name="chevron-right" size={13} strokeWidth={2.2} /></button
                >
              {/if}
            </div>
          {/each}
          {#if group.id === 'self-hostable' && canAdd}
            <div class="provider-add-shell" role="listitem">
              <button
                class="provider-add-row"
                type="button"
                onclick={(event) => add(event.currentTarget)}
              >
                <span class="provider-add-icon"
                  ><Icon name="plus" size={18} strokeWidth={1.8} /></span
                >
                <span>Add Account</span>
              </button>
            </div>
          {/if}
        </div>
      </div>
    {/if}
  {/each}
  <button class="screen-cross-link" type="button" aria-label="Settings" onclick={onSettings}>
    <Icon name="gear" size={17} />
    <span><b>Settings</b><small>Notifications, appearance and more</small></span>
    <Icon name="chevron-right" size={13} strokeWidth={2.2} />
  </button>
</section>

<style>
  :global {
    .customize-group {
      margin-bottom: 14px;
    }

    .provider-list-row {
      display: flex;
      min-height: 52px;
      align-items: center;
      gap: 5px;
      padding: 5px 7px;
      border-top: 1px solid var(--separator);
    }

    .provider-list-row:first-child {
      border-top: 0;
    }

    .provider-list-row.inactive {
      opacity: 0.55;
    }

    .provider-add-shell {
      border-top: 1px solid var(--separator);
    }

    .provider-add-row {
      display: flex;
      width: 100%;
      min-height: 42px;
      align-items: center;
      gap: 10px;
      padding: 9px 12px;
      border: 0;
      color: var(--secondary);
      background: transparent;
      font-size: 14px;
      font-weight: 600;
      text-align: left;
    }

    .provider-add-row:hover {
      color: var(--text);
      background: var(--button-hover);
    }

    /* A row fills its list: shrinking it on press would bare the list around it, so a press
       darkens it instead. */
    .provider-add-row:active {
      color: var(--text);
      background: color-mix(in srgb, var(--text) 10%, transparent);
      transform: none;
    }

    .provider-add-icon {
      display: grid;
      width: 18px;
      height: 18px;
      place-items: center;
    }

    .reorder-grip {
      position: relative;
      color: var(--tertiary);
      cursor: grab;
      font-size: 16px;
    }

    .reorder-grip::after {
      position: absolute;
      inset: -10px -8px;
      content: '';
    }

    .provider-list-main {
      display: flex;
      min-width: 0;
      flex: 1;
      align-items: center;
      flex-direction: row;
      gap: 10px;
      padding: 4px;
      border: 0;
      color: var(--text);
      background: none;
      text-align: left;
    }

    .provider-list-main > span {
      display: flex;
      min-width: 0;
      flex: 1;
      flex-direction: column;
    }

    .provider-list-main b,
    .provider-list-main small {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    .provider-list-main b {
      font-size: 13px;
    }

    .provider-list-main small {
      color: var(--secondary);
      font-size: 9px;
    }

    .provider-list-row {
      min-height: 42px;
      gap: 10px;
      padding: 9px 12px;
      border-top-color: var(--separator);
    }

    .provider-list-row > .provider-icon {
      color: var(--text);
    }

    .provider-list-main b {
      font-size: 14px;
      font-weight: 600;
    }

    .provider-list-main small {
      font-size: 11px;
    }

    /* Worth a look, not an alarm: a yellow dot rather than an error colour. */
    .provider-list-main .attention-dot {
      display: inline-block;
      width: 6px;
      height: 6px;
      margin-right: 5px;
      border-radius: 50%;
      background: #f5c400;
      vertical-align: 1px;
    }

    .switch input {
      position: absolute;
    }

    .switch span {
      width: 28px;
      height: 16px;
    }

    .chevron {
      font-size: 18px;
    }
  }
</style>
