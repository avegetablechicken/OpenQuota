<script lang="ts">
  import { getContext } from 'svelte';
  import CliProxyApiConfigSection from './CliProxyApiConfigSection.svelte';
  import Icon from './Icon.svelte';
  import ProviderIcon from './ProviderIcon.svelte';
  import ProviderNameSection from './ProviderNameSection.svelte';
  import ProviderProxySection from './ProviderProxySection.svelte';
  import type { ProviderCatalogIndex } from './metrics';
  import { canRenameProvider } from './providerNames';
  import {
    cliProxyApiProviderId,
    cliProxyApiServerName,
    cliProxyApiUpstreamLabel,
    cliProxyApiUpstreamSubtitle,
    cliProxyApiUpstreams,
  } from './cliProxyApi';
  import { sub2ApiSnapshotContext } from './sub2ApiUpstreams';
  import type { AppSettings, ProviderLayout, ProviderSnapshot } from './types';

  interface Props {
    settings: AppSettings;
    catalog: ProviderCatalogIndex;
    renamableProviderIds: string[];
    /** The server slot, from 1. */
    server: number;
    /** Opens an upstream card's own customization. */
    onOpen: (providerId: string) => void;
    onChange: (settings: AppSettings) => void;
    /** Saves settings outside the layout undo history: the server's name and proxy. */
    onNameChange: (settings: AppSettings) => void;
    onRemoved?: (warning?: string) => void;
    onContentMorph?: () => void;
    reducedMotion: boolean;
  }

  let {
    settings,
    catalog,
    renamableProviderIds,
    server,
    onOpen,
    onChange,
    onNameChange,
    onRemoved = () => {},
    onContentMorph = () => {},
    reducedMotion,
  }: Props = $props();

  const snapshotFor = getContext<((id: string) => ProviderSnapshot | null | undefined) | undefined>(
    sub2ApiSnapshotContext,
  );
  // The connection and its proxy are the server's; settings keep them under its first card.
  const leadId = $derived(cliProxyApiProviderId(server, 'codex'));
  const leadLayout = $derived(settings.providers.find((provider) => provider.id === leadId));
  const serverName = $derived(cliProxyApiServerName(server, settings.providerNames));
  const cards = $derived(
    cliProxyApiUpstreams.flatMap((upstream) => {
      const layout = settings.providers.find(
        (provider) => provider.id === cliProxyApiProviderId(server, upstream),
      );
      return layout?.detected ? [{ upstream, layout }] : [];
    }),
  );

  function setEnabled(card: ProviderLayout, enabled: boolean) {
    onChange({
      ...settings,
      providers: settings.providers.map((provider) =>
        provider.id === card.id ? { ...provider, enabled } : provider,
      ),
    });
  }
</script>

<section class="screen customize-detail" aria-label={`Customize ${serverName}`}>
  {#if leadLayout && canRenameProvider(leadId, renamableProviderIds)}
    <!-- The server's name is its card's on the dashboard; its upstream cards follow it. -->
    <ProviderNameSection
      {settings}
      provider={leadLayout}
      {catalog}
      placeholder={cliProxyApiServerName(server)}
      onChange={onNameChange}
    />
  {/if}
  <CliProxyApiConfigSection providerId={leadId} name={serverName} onRemove={onRemoved}>
    {#if cards.length > 0}
      <div class="customize-group" role="group" aria-labelledby="cliproxyapi-upstreams">
        <h2 id="cliproxyapi-upstreams">Upstreams</h2>
        <div class="customize-list" role="list">
          {#each cards as { upstream, layout } (layout.id)}
            {@const subtitle = cliProxyApiUpstreamSubtitle(snapshotFor?.(layout.id))}
            <div role="listitem" class="provider-list-row" class:inactive={!layout.enabled}>
              <button class="provider-list-main" type="button" onclick={() => onOpen(layout.id)}
                ><ProviderIcon providerId={upstream} /><span
                  ><b>{cliProxyApiUpstreamLabel(upstream)}</b><small
                    >{#if subtitle.tone === 'warning'}<i class="attention-dot" aria-hidden="true"
                      ></i>{/if}{subtitle.text}</small
                  ></span
                ></button
              >
              <label class="switch"
                ><input
                  aria-label={`Show ${cliProxyApiUpstreamLabel(upstream)}`}
                  type="checkbox"
                  checked={layout.enabled}
                  onchange={(event) => setEnabled(layout, event.currentTarget.checked)}
                /><span></span></label
              >
              <button
                class="chevron"
                type="button"
                aria-label={`Customize ${cliProxyApiUpstreamLabel(upstream)}`}
                onclick={() => onOpen(layout.id)}
                ><Icon name="chevron-right" size={13} strokeWidth={2.2} /></button
              >
            </div>
          {/each}
        </div>
      </div>
    {/if}
    {#if leadLayout}
      <ProviderProxySection
        {settings}
        provider={leadLayout}
        onChange={onNameChange}
        {onContentMorph}
        {reducedMotion}
      />
    {/if}
  </CliProxyApiConfigSection>
</section>

<style>
  .customize-group {
    margin-bottom: 14px;
  }

  .attention-dot {
    display: inline-block;
    width: 6px;
    height: 6px;
    margin-right: 5px;
    border-radius: 50%;
    background: #f5c400;
    vertical-align: 1px;
  }
</style>
