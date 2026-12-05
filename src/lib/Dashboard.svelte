<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import { flip } from 'svelte/animate';
  import { SvelteMap, SvelteSet } from 'svelte/reactivity';
  import { scale, slide } from 'svelte/transition';
  import { reorderFlip, springMotion, verticalSlide } from './motion';
  import { pointerReorder } from './pointerReorder';
  import ProviderIcon from './ProviderIcon.svelte';
  import ProviderLinks from './ProviderLinks.svelte';
  import ProviderLinksExpander from './ProviderLinksExpander.svelte';
  import ProviderNoticeRow from './ProviderNoticeRow.svelte';
  import Icon from './Icon.svelte';
  import MetricRenderer from './MetricRenderer.svelte';
  import TotalSpend from './TotalSpend.svelte';
  import {
    bindDashboardShortcuts,
    SPEND_PERIODS,
    stepCycle,
    USAGE_VIEW_MODES,
    type DashboardShortcut,
  } from './dashboardShortcuts';
  import type { SpendProjection } from './totalSpend';
  import type { ProviderCatalogIndex } from './metrics';
  import { canRenameProvider } from './providerNames';
  import { canAddStar, canToggleStar } from './metricPolicy';
  import {
    cliProxyApiLeadId,
    cliProxyApiProviderId,
    cliProxyApiServerName,
    cliProxyApiServerScreen,
    cliProxyApiUpstreamLabel,
    cliProxyApiUpstreams,
    connectionAccountName,
    isCliProxyApiProvider,
    parseCliProxyApiId,
  } from './cliProxyApi';
  import { isDashboardCard, moveProviderBlock } from './providerOrder';
  import {
    isSub2ApiSubscription,
    officialMetricIdFor,
    showSub2ApiMetric,
  } from './sub2ApiUpstreams';
  import { popupMenu, type NativeMenuEntry } from './nativeMenu';
  import { accountNotches } from './accountNotches';
  import {
    availableUsageScopes,
    shouldShowProviderForMode,
    PROVIDER_USAGE_SCOPE_LABELS,
    usageHistoriesForMode,
  } from './usageScopes';
  import type {
    AppSettings,
    MetricLayout,
    MetricPolicy,
    ProviderLayout,
    ProviderLink,
    ProviderSnapshot,
    UpdateProgress,
    UpdateFailure,
    UsageViewMode,
    UsageViewState,
    UsageHistories,
    UsageScope,
    UpdateStatus,
  } from './types';

  interface Props {
    viewState: UsageViewState;
    settings: AppSettings;
    now: number;
    catalog: ProviderCatalogIndex;
    renamableProviderIds: string[];
    metricPolicies: Record<string, MetricPolicy>;
    providerLinks?: Record<string, ProviderLink[]>;
    onSettingsChange: (settings: AppSettings) => void;
    onCustomizationChange: (settings: AppSettings) => void;
    onReorderStart: () => void;
    onReorderEnd: (moved: boolean, cancelled?: boolean) => void;
    onCustomize: () => void;
    onOpenProviderCustomize: (providerId: string) => void;
    /** Opens a CLIProxyAPI server's screen. */
    onOpenServerCustomize?: (server: number) => void;
    onRenameProvider: (providerId: string) => void;
    onShare: (
      providerId: string,
      viewMode: UsageViewMode,
      accountId?: string,
      accountExpansion?: Record<string, boolean>,
    ) => void;
    onShareTotal: (projections: SpendProjection[]) => boolean | Promise<boolean>;
    onRefresh: (providerId: string) => void | Promise<void>;
    onOpenProviderLink: (providerId: string, linkIndex: number) => void;
    onContentMorph: () => void;
    reducedMotion: boolean;
    updateStatus: UpdateStatus | null;
    installingUpdate: boolean;
    updateProgress: UpdateProgress | null;
    updateError: UpdateFailure | null;
    onInstallUpdate: () => void;
    onOpenUpdatePage: () => void;
  }
  let {
    viewState,
    settings,
    now,
    catalog,
    renamableProviderIds,
    metricPolicies,
    providerLinks = {},
    onSettingsChange,
    onCustomizationChange,
    onReorderStart,
    onReorderEnd,
    onCustomize,
    onOpenProviderCustomize,
    onOpenServerCustomize = () => {},
    onRenameProvider,
    onShare,
    onShareTotal,
    onRefresh,
    onOpenProviderLink,
    onContentMorph,
    reducedMotion,
    updateStatus,
    installingUpdate,
    updateProgress,
    updateError,
    onInstallUpdate,
    onOpenUpdatePage,
  }: Props = $props();
  const metricDefinition = (id: string) => catalog.metric(id);
  interface MetricRenderRow {
    key: string;
    metric: MetricLayout;
    usageScope?: UsageScope;
    scopeHeading?: UsageScope;
    groupedScope: boolean;
    reorderable: boolean;
    visible: boolean;
  }
  function isHistoryMetric(metric: MetricLayout) {
    const source = metricDefinition(metric.id)?.source.kind;
    return source === 'usage' || source === 'trend';
  }
  function isUsagePeriodMetric(metric: MetricLayout) {
    return metricDefinition(metric.id)?.source.kind === 'usage';
  }
  function metricUsageScope(metric: MetricLayout) {
    return metricDefinition(metric.id)?.usageScope;
  }
  function metricRenderRows(
    metrics: MetricLayout[],
    histories: UsageHistories,
    viewMode: UsageViewMode,
  ): MetricRenderRow[] {
    const allScopes = availableUsageScopes(histories);
    const activeScopes = usageHistoriesForMode(histories, viewMode).map(({ scope }) => scope);
    const groupScopes = viewMode === 'all' && activeScopes.length > 1;
    if (!groupScopes) {
      if (allScopes.length <= 1) {
        return metrics.map((metric) => {
          const declaredScope = metricUsageScope(metric);
          const visible = declaredScope
            ? activeScopes.includes(declaredScope)
            : !isHistoryMetric(metric) || activeScopes.length > 0;
          return {
            key: metric.id,
            metric,
            usageScope: isHistoryMetric(metric) ? allScopes[0] : declaredScope,
            groupedScope: false,
            reorderable: true,
            visible,
          };
        });
      }

      return metrics.flatMap((metric): MetricRenderRow[] => {
        if (isUsagePeriodMetric(metric)) {
          return allScopes.map((usageScope) => ({
            key: `${metric.id}:${usageScope}`,
            metric,
            usageScope,
            groupedScope: false,
            reorderable: true,
            visible: activeScopes.includes(usageScope),
          }));
        }
        const declaredScope = metricUsageScope(metric);
        const visible = declaredScope
          ? activeScopes.includes(declaredScope)
          : !isHistoryMetric(metric) || activeScopes.length > 0;
        return [
          {
            key: metric.id,
            metric,
            usageScope: declaredScope,
            groupedScope: false,
            reorderable: true,
            visible,
          },
        ];
      });
    }

    const rows: MetricRenderRow[] = [];
    const periodMetrics = metrics.filter(isUsagePeriodMetric);
    let periodMetricsInserted = false;
    const renderedScopeHeadings = new SvelteSet<UsageScope>();
    for (const metric of metrics) {
      if (isHistoryMetric(metric) && !isUsagePeriodMetric(metric)) {
        rows.push({
          key: metric.id,
          metric,
          groupedScope: false,
          reorderable: true,
          visible: activeScopes.length > 0,
        });
      } else if (isUsagePeriodMetric(metric)) {
        if (periodMetricsInserted) continue;
        for (const [scopeIndex, usageScope] of allScopes.entries()) {
          for (const [metricIndex, periodMetric] of periodMetrics.entries()) {
            rows.push({
              key: `${periodMetric.id}:${usageScope}`,
              metric: periodMetric,
              usageScope,
              scopeHeading:
                metricIndex === 0 && !renderedScopeHeadings.has(usageScope)
                  ? usageScope
                  : undefined,
              groupedScope: true,
              reorderable: scopeIndex === 0,
              visible: true,
            });
          }
          renderedScopeHeadings.add(usageScope);
        }
        periodMetricsInserted = true;
      } else {
        const usageScope = metricUsageScope(metric);
        rows.push({
          key: metric.id,
          metric,
          usageScope,
          scopeHeading:
            usageScope && !renderedScopeHeadings.has(usageScope) ? usageScope : undefined,
          groupedScope: usageScope !== undefined,
          reorderable: true,
          visible: true,
        });
        if (usageScope) renderedScopeHeadings.add(usageScope);
      }
    }
    return rows;
  }
  function metricRowLabel(row: MetricRenderRow) {
    const label = metricDefinition(row.metric.id)?.label ?? row.metric.id;
    return row.usageScope && row.groupedScope
      ? `${label} ${PROVIDER_USAGE_SCOPE_LABELS[row.usageScope]}`
      : label;
  }
  const providerDisplayName = (id: string) =>
    catalog.resolvedDisplayName(id, settings.providerNames);
  const providerMessage = (id: string, message: string) =>
    catalog.displayMessage(id, message, providerDisplayName(id));
  const providerSupportsSpend = (id: string) => catalog.supportsSpend(id);
  const linksForProvider = (id: string) => providerLinks[id] ?? catalog.provider(id)?.links ?? [];
  function emptyProviderSnapshot(providerId: string): ProviderSnapshot {
    return {
      providerId,
      plan: null,
      quotas: [],
      valueMetrics: [],
      statusMetrics: [],
      notices: [],
      usageHistories: {},
      warnings: [],
      refreshedAt: '1970-01-01T00:00:00.000Z',
    };
  }
  async function retryProvider(event: MouseEvent, providerId: string, refreshing: boolean) {
    if (refreshing) return;
    const button = event.currentTarget as HTMLButtonElement;
    const providerSection = button.closest<HTMLElement>('.provider-section');
    await onRefresh(providerId);
    await tick();
    if (!button.isConnected) providerSection?.focus({ preventScroll: true });
  }
  const accountExpansion = new SvelteMap<string, boolean>();
  const cardLinksExpansion = new SvelteMap<string, boolean>();
  let demandMorphing = $state(false);
  let providerReordering = $state(false);
  let providerReorderActive = false;
  let usageViewMode = $state<UsageViewMode>('all');
  let demandMorphTimer: ReturnType<typeof setTimeout> | undefined;
  const strictActiveConfiguration = $derived(settings.strictActiveConfiguration ?? true);
  // An active relay card takes its official card's place, unless the official card is disabled:
  // then the relay keeps its own place and moves as itself.
  function strictOrderAnchorId(providerId: string): string {
    const official = viewState.activeProviderUpstreams?.[providerId];
    const enabled = settings.providers.some(
      (provider) => provider.id === official && provider.enabled,
    );
    return official && enabled ? official : providerId;
  }
  const dashboardProviders = $derived.by(() => {
    const indexed = settings.providers
      .map((provider, index) => ({
        provider,
        index,
        active: isDashboardCard(provider, settings, viewState, catalog),
      }))
      .filter(({ provider }) =>
        isDashboardCard(provider, { strictActiveConfiguration: false }, viewState, catalog),
      );
    if (!strictActiveConfiguration) return indexed;
    const officialOrder = new Map(
      settings.providers.map((provider, index) => [provider.id, index]),
    );
    return indexed.sort((left, right) => {
      const leftAnchor = left.active
        ? (officialOrder.get(strictOrderAnchorId(left.provider.id)) ?? left.index)
        : left.index;
      const rightAnchor = right.active
        ? (officialOrder.get(strictOrderAnchorId(right.provider.id)) ?? right.index)
        : right.index;
      return leftAnchor - rightAnchor || left.index - right.index;
    });
  });
  const enabledProviders = $derived(
    dashboardProviders.filter(({ active }) => active).map(({ provider }) => provider),
  );
  const providerParts = $derived(
    dashboardProviders.flatMap(({ provider, active }) => {
      const state = viewState.providers[provider.id];
      const snapshot = state?.snapshot ?? emptyProviderSnapshot(provider.id);
      const allRows = snapshot.accounts?.map((account) => ({
        provider,
        state,
        snapshot: account.snapshot,
        accountId: account.id as string | undefined,
        displayName: providerDisplayName(provider.id),
        upstreamAccountName: connectionAccountName(account.name) as string | undefined,
        key: `${provider.id}/${account.id}`,
      })) ?? [
        {
          provider,
          state,
          snapshot,
          accountId: undefined,
          upstreamAccountName: undefined as string | undefined,
          displayName: providerDisplayName(provider.id),
          key: provider.id,
        },
      ];
      if (allRows.length === 0) return [];
      const rows = allRows
        .filter(({ snapshot }) => shouldShowProviderForMode(snapshot.usageHistories, usageViewMode))
        .map(({ provider, state, snapshot, accountId, displayName, upstreamAccountName, key }) => {
          const error = state?.error ? providerMessage(provider.id, state.error) : null;
          const localStatus = snapshot.usageHistories.localDeviceStatus;
          const warnings = [
            ...snapshot.warnings,
            ...(localStatus?.warnings ?? []),
            ...(localStatus?.error ? [localStatus.error] : []),
          ].map((warning) => providerMessage(provider.id, warning));
          const eligibleMetrics = provider.metrics.filter((metric) => {
            if (
              !metric.enabled ||
              !showSub2ApiMetric(
                snapshot,
                metric.id,
                metricPolicies[provider.id],
                isSub2ApiSubscription(state?.snapshot),
              )
            )
              return false;
            const source = metricDefinition(metric.id)?.source.kind;
            const metricScope = metricUsageScope(metric);
            if (metricScope && !snapshot.usageHistories[metricScope]) return false;
            return (
              (source !== 'usage' && source !== 'trend') ||
              availableUsageScopes(snapshot.usageHistories).length > 0
            );
          });
          const alwaysMetrics = eligibleMetrics.filter(
            (metric) => metric.section === 'alwaysVisible',
          );
          const demandMetrics = eligibleMetrics.filter((metric) => metric.section === 'onDemand');
          const alwaysRows = metricRenderRows(
            alwaysMetrics,
            snapshot.usageHistories,
            usageViewMode,
          );
          const demandRows = metricRenderRows(
            demandMetrics,
            snapshot.usageHistories,
            usageViewMode,
          );
          const links = linksForProvider(provider.id);
          return {
            provider,
            state,
            snapshot,
            accountId,
            displayName,
            upstreamAccountName,
            expanded:
              accountId === undefined
                ? provider.expanded
                : (accountExpansion.get(key) ?? provider.expanded),
            key,
            error,
            warnings,
            alwaysRows,
            demandRows,
            hasDemandSection: demandRows.some((row) => row.visible) || links.length > 0,
            links,
          };
        });
      const error = state?.error ? providerMessage(provider.id, state.error) : null;
      return [
        {
          provider,
          active,
          state,
          error,
          warnings: [...new Set(rows.flatMap((row) => row.warnings))],
          displayName: providerDisplayName(provider.id),
          rows,
          visible: active && rows.length > 0,
        },
      ];
    }),
  );
  type ProviderPart = (typeof providerParts)[number];
  /** One card per provider, except a CLIProxyAPI server: its upstreams share one card. */
  const dashboardSlots = $derived.by(() => {
    const activeServerKeys = new Set(
      providerParts.flatMap((part) => {
        if (!part.active) return [];
        const card = parseCliProxyApiId(part.provider.id);
        return card ? [cliProxyApiServerScreen(card.server)] : [];
      }),
    );
    const groups: Array<{ key: string; server: number | null; parts: ProviderPart[] }> = [];
    const deferredParts: Array<{ key: string; part: ProviderPart }> = [];
    for (const part of providerParts) {
      const card = parseCliProxyApiId(part.provider.id);
      if (!card) {
        groups.push({ key: part.provider.id, server: null, parts: [part] });
        continue;
      }
      const key = cliProxyApiServerScreen(card.server);
      const group = groups.find((item) => item.key === key);
      if (group) group.parts.push(part);
      else if (!part.active && activeServerKeys.has(key)) deferredParts.push({ key, part });
      else groups.push({ key, server: card.server, parts: [part] });
    }
    for (const { key, part } of deferredParts) {
      groups.find((item) => item.key === key)?.parts.push(part);
    }
    return groups.map(({ key, server, parts }) => {
      const [first] = parts;
      if (server === null) {
        const multiAccount = first.rows.length > 1;
        const links = linksForProvider(first.provider.id);
        return {
          ...first,
          key,
          server,
          ids: [first.provider.id],
          parts: [{ ...first, upstream: undefined }],
          multiAccount,
          cardLinks:
            multiAccount && links.length > 0 ? { providerId: first.provider.id, links } : null,
          refreshing: Boolean(first.state?.refreshing),
          stale: first.state?.stale ? first.state.snapshot : null,
        };
      }
      // Each upstream shows only its accounts, in upstream order; one with
      // no list yet has nothing to show beside its error.
      const upstreamParts = cliProxyApiUpstreams.flatMap((upstream) =>
        parts
          .filter((part) => part.provider.id === cliProxyApiProviderId(server, upstream))
          .map((part) => ({
            ...part,
            upstream,
            error:
              part.active && part.error
                ? `${cliProxyApiUpstreamLabel(upstream)}: ${part.error}`
                : null,
            rows: part.active ? part.rows.filter((row) => row.accountId !== undefined) : [],
          })),
      );
      const activeParts = upstreamParts.filter((part) => part.active);
      const errors = activeParts.flatMap((part) => (part.error ? [part.error] : []));
      const staleState = activeParts.find((part) => part.state?.stale && part.state.snapshot);
      const linkedPart = activeParts.find((part) => linksForProvider(part.provider.id).length > 0);
      const cardLinks = linkedPart
        ? { providerId: linkedPart.provider.id, links: linksForProvider(linkedPart.provider.id) }
        : null;
      return {
        key,
        server,
        ids: cliProxyApiUpstreams.map((upstream) => cliProxyApiProviderId(server, upstream)),
        provider: first.provider,
        state: first.state,
        error: errors.length > 0 ? errors.join('\n') : null,
        warnings: [...new Set(activeParts.flatMap((part) => part.warnings))],
        displayName: cliProxyApiServerName(server, settings.providerNames),
        rows: upstreamParts.flatMap((part) => part.rows),
        parts: upstreamParts,
        multiAccount: true,
        cardLinks,
        visible: activeParts.some((part) => part.rows.length > 0 || part.error),
        refreshing: activeParts.some((part) => part.state?.refreshing),
        stale: staleState?.state?.snapshot ?? null,
      };
    });
  });
  const providerUsage = $derived(
    enabledProviders
      .filter((provider) => providerSupportsSpend(provider.id))
      .flatMap((provider) => {
        const usageHistories = viewState.providers[provider.id]?.snapshot?.usageHistories;
        return usageHistories && availableUsageScopes(usageHistories).length > 0
          ? [{ id: provider.id, usageHistories }]
          : [];
      }),
  );

  function updateProvider(next: ProviderLayout, customization = true) {
    const changed = {
      ...settings,
      providers: settings.providers.map((item) => (item.id === next.id ? next : item)),
    };
    (customization ? onCustomizationChange : onSettingsChange)(changed);
  }
  function startContentMorph() {
    window.clearTimeout(demandMorphTimer);
    demandMorphing = !reducedMotion;
    if (demandMorphing) {
      demandMorphTimer = window.setTimeout(
        () => (demandMorphing = false),
        springMotion(false).duration + 34,
      );
    }
    onContentMorph();
  }
  function setUsageViewMode(next: UsageViewMode) {
    if (next === usageViewMode) return;
    startContentMorph();
    usageViewMode = next;
  }
  function toggleDemandMetrics(provider: ProviderLayout, key: string, accountId?: string) {
    startContentMorph();
    if (accountId !== undefined) {
      accountExpansion.set(key, !(accountExpansion.get(key) ?? provider.expanded));
    } else {
      updateProvider({ ...provider, expanded: !provider.expanded }, false);
    }
  }
  function toggleCardLinks(key: string, defaultExpanded: boolean) {
    startContentMorph();
    cardLinksExpansion.set(key, !(cardLinksExpansion.get(key) ?? defaultExpanded));
  }
  onDestroy(() => window.clearTimeout(demandMorphTimer));
  function startProviderReorder() {
    providerReorderActive = true;
    providerReordering = true;
    onReorderStart();
  }
  function endProviderReorder(moved: boolean, cancelled?: boolean) {
    providerReorderActive = false;
    onReorderEnd(moved, cancelled);
    void tick().then(() => {
      if (!providerReorderActive) providerReordering = false;
    });
  }
  function reorderProvider(draggedKey: string, targetKey: string) {
    if (draggedKey === targetKey) return;
    const ids = (key: string) => {
      const slot = dashboardSlots.find((item) => item.key === key);
      if (strictActiveConfiguration && slot) {
        // Move the official provider anchor(s) so strict official-order sorting reflects the drag.
        const anchors = [
          ...new Set(
            slot.parts
              .filter((part) => part.active)
              .map((part) => strictOrderAnchorId(part.provider.id))
              .filter((id) =>
                settings.providers.some((provider) => provider.id === id && provider.enabled),
              ),
          ),
        ];
        if (anchors.length > 0) return anchors;
      }
      return slot?.ids ?? [key];
    };
    const providers = moveProviderBlock(settings.providers, ids(draggedKey), ids(targetKey));
    if (providers) onCustomizationChange({ ...settings, providers });
  }
  function reorderMetric(
    draggedMetricId: string,
    providerId: string,
    targetMetricId: string,
    targetSection: MetricLayout['section'],
  ) {
    const provider = settings.providers.find((item) => item.id === providerId);
    if (!provider || draggedMetricId === targetMetricId) return;
    const metrics = [...provider.metrics];
    const from = metrics.findIndex((metric) => metric.id === draggedMetricId);
    const to = metrics.findIndex((metric) => metric.id === targetMetricId);
    if (from < 0 || to < 0) return;
    const [source] = metrics.splice(from, 1);
    const moved = { ...source, section: targetSection };
    metrics.splice(to, 0, moved);
    updateProvider({ ...provider, metrics });
  }
  function reorderMetricToTarget(
    draggedMetricId: string,
    providerId: string,
    targetMetricId: string,
  ) {
    const metrics = settings.providers.find((provider) => provider.id === providerId)?.metrics;
    if (targetMetricId === 'section:onDemand') {
      // The divider sits between the sections: crossing it upward ends the
      // Always Visible list, crossing it downward starts the On Demand list.
      const dragged = metrics?.find((metric) => metric.id === draggedMetricId);
      if (dragged?.section === 'onDemand') {
        moveMetricIntoSection(draggedMetricId, providerId, 'alwaysVisible');
      } else {
        moveMetricIntoSection(draggedMetricId, providerId, 'onDemand', 'start');
      }
      return;
    }
    const target = metrics?.find((metric) => metric.id === targetMetricId);
    if (target) reorderMetric(draggedMetricId, providerId, targetMetricId, target.section);
  }
  function moveMetricIntoSection(
    draggedMetricId: string,
    providerId: string,
    section: MetricLayout['section'],
    at: 'start' | 'end' = 'end',
  ) {
    const provider = settings.providers.find((item) => item.id === providerId);
    if (!provider) return;
    const metrics = [...provider.metrics];
    const from = metrics.findIndex((metric) => metric.id === draggedMetricId);
    if (from < 0) return;
    const [source] = metrics.splice(from, 1);
    const firstInSection = metrics.findIndex((metric) => metric.section === section);
    const lastInSection = metrics.reduce(
      (last, metric, index) => (metric.section === section ? index : last),
      -1,
    );
    const insertAt =
      at === 'start' && firstInSection >= 0
        ? firstInSection
        : lastInSection >= 0
          ? lastInSection + 1
          : section === 'alwaysVisible'
            ? 0
            : metrics.length;
    metrics.splice(insertAt, 0, { ...source, section });
    updateProvider({ ...provider, metrics });
  }
  // The system draws these menus where the pointer is, as it does every
  // context menu of the platform.
  function openProviderMenu(event: MouseEvent, providerId: string, accountId?: string) {
    event.preventDefault();
    if (!settings.providers.some((item) => item.id === providerId)) return;
    const name = providerDisplayName(providerId);
    const entries: NativeMenuEntry[] = [
      { text: `Hide ${name}`, action: () => hideProvider(providerId) },
      'separator',
      { text: `Refresh ${name}`, action: () => void onRefresh(providerId) },
    ];
    // A CLIProxyAPI card's name is its server's.
    const renamed = isCliProxyApiProvider(providerId) ? cliProxyApiLeadId(providerId) : providerId;
    if (canRenameProvider(renamed, renamableProviderIds)) {
      entries.push({ text: 'Rename…', action: () => onRenameProvider(renamed) });
    }
    entries.push(
      { text: 'Customize…', action: () => onOpenProviderCustomize(providerId) },
      'separator',
      {
        text: 'Share Screenshot',
        action: () =>
          onShare(providerId, usageViewMode, accountId, Object.fromEntries(accountExpansion)),
      },
    );
    void popupMenu(entries, { x: event.clientX, y: event.clientY }).catch(() => undefined);
  }
  /** A CLIProxyAPI server's card speaks for every upstream it shows. */
  function openServerMenu(event: MouseEvent, server: number, ids: string[]) {
    event.preventDefault();
    const shown = ids.filter((id) => enabledProviders.some((provider) => provider.id === id));
    const name = cliProxyApiServerName(server, settings.providerNames);
    const entries: NativeMenuEntry[] = [
      {
        text: `Hide ${name}`,
        action: () =>
          onCustomizationChange({
            ...settings,
            providers: settings.providers.map((provider) =>
              ids.includes(provider.id) ? { ...provider, enabled: false } : provider,
            ),
          }),
      },
      'separator',
      {
        text: `Refresh ${name}`,
        action: () => void Promise.all(shown.map((id) => onRefresh(id))),
      },
    ];
    const lead = cliProxyApiLeadId(ids[0]);
    if (canRenameProvider(lead, renamableProviderIds)) {
      entries.push({ text: 'Rename…', action: () => onRenameProvider(lead) });
    }
    entries.push({ text: 'Customize…', action: () => onOpenServerCustomize(server) });
    void popupMenu(entries, { x: event.clientX, y: event.clientY }).catch(() => undefined);
  }
  function openMetricMenu(event: MouseEvent, providerId: string, metricId: string) {
    event.preventDefault();
    event.stopPropagation();
    const provider = settings.providers.find((item) => item.id === providerId);
    const metric = provider?.metrics.find((item) => item.id === metricId);
    if (!provider || !metric) return;
    const entries: NativeMenuEntry[] = [
      { text: 'Hide', action: () => patchMetric(providerId, metricId, { enabled: false }) },
    ];
    const policy = metricPolicies[providerId];
    const officialAnchorId = strictActiveConfiguration
      ? viewState.activeProviderUpstreams?.[providerId]
      : undefined;
    const starOwner = officialAnchorId
      ? settings.providers.find((item) => item.id === officialAnchorId)
      : provider;
    const starMetricId =
      officialAnchorId && starOwner ? officialMetricIdFor(officialAnchorId, metricId) : metricId;
    const starMetric =
      starOwner && starMetricId
        ? starOwner.metrics.find((item) => item.id === starMetricId)
        : undefined;
    const starPolicy = starOwner ? metricPolicies[starOwner.id] : policy;
    if (starOwner && starMetric && canToggleStar(starPolicy, starMetric)) {
      entries.push({
        text: starMetric.pinned ? 'Unstar' : 'Star for menu bar',
        enabled: starMetric.pinned || canAddStar(starPolicy, starOwner.metrics),
        action: () => patchMetric(starOwner.id, starMetric.id, { pinned: !starMetric.pinned }),
      });
    }
    entries.push(
      'separator',
      {
        text: `Refresh ${providerDisplayName(providerId)}`,
        action: () => void onRefresh(providerId),
      },
      { text: 'Customize…', action: () => onOpenProviderCustomize(providerId) },
    );
    void popupMenu(entries, { x: event.clientX, y: event.clientY }).catch(() => undefined);
  }
  function patchMetric(providerId: string, metricId: string, patch: Partial<MetricLayout>) {
    const provider = settings.providers.find((item) => item.id === providerId);
    if (!provider) return;
    updateProvider({
      ...provider,
      metrics: provider.metrics.map((metric) =>
        metric.id === metricId ? { ...metric, ...patch } : metric,
      ),
    });
  }
  function hideProvider(providerId: string) {
    const provider = settings.providers.find((item) => item.id === providerId);
    if (provider) updateProvider({ ...provider, enabled: false });
  }
  function dismissDetection() {
    onSettingsChange({ ...settings, detectionNoticeDismissed: true });
  }
  function stalenessTooltip(snapshot: ProviderSnapshot) {
    const refreshedAt =
      Date.parse(snapshot.refreshedAt) === 0
        ? (snapshot.usageHistories.localDeviceStatus?.refreshedAt ?? snapshot.refreshedAt)
        : snapshot.refreshedAt;
    if (Date.parse(refreshedAt) === 0) return 'Last update time unavailable';
    const elapsedSeconds = Math.max(0, Math.floor((now - Date.parse(refreshedAt)) / 1000));
    if (!Number.isFinite(elapsedSeconds)) return 'Last update time unavailable';
    if (elapsedSeconds < 60) return 'Last updated moments ago';
    const minutes = Math.floor(elapsedSeconds / 60);
    if (minutes < 60) return `Last updated ${minutes}m ago`;
    const hours = Math.floor(minutes / 60);
    const remainingMinutes = minutes % 60;
    return `Last updated ${hours}h${remainingMinutes ? ` ${remainingMinutes}m` : ''} ago`;
  }
  function applyDashboardShortcut(shortcut: DashboardShortcut) {
    if (shortcut.kind === 'period') {
      onSettingsChange({
        ...settings,
        totalSpendPeriod: stepCycle(SPEND_PERIODS, settings.totalSpendPeriod, shortcut.direction),
      });
      return;
    }
    setUsageViewMode(stepCycle(USAGE_VIEW_MODES, usageViewMode, shortcut.direction));
  }
  // Total Spend holds the only period and scope switchers, so without it the
  // shortcuts would change views the page gives no way to see or undo.
  const showsTotalSpend = $derived(settings.showTotalSpend && providerUsage.length > 0);
  $effect(() => {
    if (!showsTotalSpend && usageViewMode !== 'all') usageViewMode = 'all';
  });
  $effect(() => (showsTotalSpend ? bindDashboardShortcuts(applyDashboardShortcut) : undefined));
</script>

{#if updateStatus?.available && updateStatus.version !== settings.dismissedUpdateVersion}
  <section class="hint-card update-banner" aria-label="Update Available">
    <span class="hint-card__icon"><Icon name="refresh" size={16} strokeWidth={2} /></span>
    <div>
      <strong>Update Available</strong>
      <span>OpenQuota {updateStatus.version} is ready to download.</span>
      {#if updateStatus.body}<details class="update-notes">
          <summary>What’s new</summary>
          <p>{updateStatus.body}</p>
        </details>{/if}
      {#if installingUpdate && updateProgress}
        <div
          class="update-progress"
          role="progressbar"
          aria-label="Update download"
          aria-valuemin="0"
          aria-valuemax="100"
          aria-valuenow={updateProgress.phase === 'installing'
            ? 100
            : (updateProgress.percent ?? undefined)}
        >
          <span
            style:width={`${updateProgress.phase === 'installing' ? 100 : (updateProgress.percent ?? 8)}%`}
          ></span>
        </div>
        <small>
          {updateProgress.phase === 'installing'
            ? 'Installing update…'
            : updateProgress.phase === 'retrying'
              ? 'Download interrupted. Retrying…'
              : updateProgress.percent === null
                ? 'Downloading update…'
                : `Downloading update… ${updateProgress.percent}%`}
        </small>
      {/if}
      {#if updateError}<div class="update-error" role="alert">
          <strong>{updateError.message}</strong><small>{updateError.action}</small>
        </div>{/if}
    </div>
    <div class="update-actions">
      <button
        type="button"
        class="update-primary-action"
        onclick={updateStatus.installable ? onInstallUpdate : onOpenUpdatePage}
        disabled={installingUpdate}
        >{updateStatus.installable
          ? installingUpdate
            ? 'Updating…'
            : updateError?.retryable
              ? 'Try Again'
              : 'Install Update'
          : 'Download from GitHub'}</button
      >
      {#if updateStatus.installable && !installingUpdate}
        <button type="button" class="update-release-action" onclick={onOpenUpdatePage}
          >View Release</button
        >
      {/if}
    </div>
    <button
      class="hint-card__dismiss"
      type="button"
      aria-label="Dismiss"
      onclick={() =>
        onSettingsChange({
          ...settings,
          dismissedUpdateVersion: updateStatus?.version ?? null,
        })}><Icon name="close" size={10} strokeWidth={2.2} /></button
    >
  </section>
{/if}

{#if !settings.detectionNoticeDismissed}
  <section class="detection-card" out:scale={{ start: 0.95, ...springMotion(reducedMotion) }}>
    <div>
      <strong>Welcome to OpenQuota</strong><span
        >We set you up with the AI tools found on your computer. Add or hide providers any time.</span
      >
    </div>
    <button type="button" onclick={onCustomize}>Open Customize</button>
    <button class="dismiss" type="button" aria-label="Dismiss" onclick={dismissDetection}
      ><Icon name="close" size={10} strokeWidth={2.2} /></button
    >
  </section>
{/if}

{#if showsTotalSpend}
  <TotalSpend
    providers={providerUsage}
    {settings}
    {catalog}
    viewMode={usageViewMode}
    {reducedMotion}
    onViewModeChange={setUsageViewMode}
    onChange={onSettingsChange}
    onShare={onShareTotal}
  />
{/if}

{#each dashboardSlots as { key: slotKey, server, ids, parts, multiAccount, cardLinks, error, warnings, displayName, rows, visible, refreshing, stale } (slotKey)}
  <div
    class="provider-reorder-shell"
    class:provider-reorder-shell--visible={visible}
    class:provider-reorder-shell--content-morph={demandMorphing}
    animate:flip={reorderFlip(reducedMotion || demandMorphing || !providerReordering)}
  >
    {#if visible}
      <!-- The card's shared links open under its last account's arrow when it has one,
           so the card never ends in two arrows; otherwise they keep their own. -->
      {@const lastAccount = rows.at(-1)}
      {@const linksInLastAccount =
        cardLinks !== null &&
        lastAccount !== undefined &&
        lastAccount.demandRows.some((row) => row.visible)}
      <div class="provider-morph-slot" transition:verticalSlide={springMotion(reducedMotion)}>
        <section
          class="provider-section"
          data-provider-id={server === null ? parts[0].provider.id : slotKey}
          data-reorder-group="dashboard-providers"
          data-reorder-id={slotKey}
          role="group"
          tabindex="-1"
          aria-label={`${displayName} provider`}
          use:pointerReorder={{
            id: slotKey,
            group: 'dashboard-providers',
            label: displayName,
            gripOnly: true,
            touchGripOnly: true,
            onReorder: (targetId) => reorderProvider(slotKey, targetId),
            onStart: startProviderReorder,
            onEnd: endProviderReorder,
          }}
          oncontextmenu={(event) =>
            server === null
              ? openProviderMenu(event, parts[0].provider.id)
              : openServerMenu(event, server, ids)}
        >
          <header
            class="provider-header"
            data-reorder-handle
            role="group"
            aria-label={`Drag ${displayName} to reorder`}
          >
            <span
              class="drag-grip"
              data-reorder-handle
              data-reorder-touch-handle
              role="button"
              tabindex="0"
              aria-label={`Move ${displayName}`}
              aria-describedby="reorder-instructions"
              aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"
              ><Icon name="grip-dots" size={13} /></span
            >
            <h1 title={displayName}>{displayName}</h1>
            {#if server === null && rows.length === 1 && rows[0]?.snapshot.plan}<span class="plan"
                >{rows[0].snapshot.plan}</span
              >{/if}
            {#if stale}<span class="status-badge" data-tooltip={stalenessTooltip(stale)}
                >Outdated<span class="sr-only">. {stalenessTooltip(stale)}</span></span
              >{/if}
            <span
              class="provider-status-slot"
              class:active={Boolean(refreshing || error || warnings.length > 0)}
            >
              {#if refreshing}
                <span class="provider-refreshing" aria-label="Refreshing"
                  ><Icon name="refresh" size={12} strokeWidth={2} /></span
                >
              {:else if error}
                <span class="provider-warning" data-tooltip={error} aria-hidden="true"
                  ><Icon name="warning" size={12} strokeWidth={2} /></span
                >
              {:else if warnings.length > 0}
                <span
                  class="provider-warning"
                  role="status"
                  data-tooltip={warnings.join('\n')}
                  aria-label={warnings.join(' ')}
                  ><Icon name="warning" size={12} strokeWidth={2} /><span class="sr-only"
                    >{warnings.join(' ')}</span
                  ></span
                >
              {/if}
            </span>
            <span class="provider-mark"
              >{#if server === null}<ProviderIcon
                  providerId={parts[0].provider.id}
                  size={17}
                />{:else}<ProviderIcon
                  providerId={ids[0]}
                  upstreamProvider={null}
                  size={17}
                />{/if}</span
            >
          </header>
          <section
            class="provider-card"
            class:provider-card--notched={multiAccount}
            aria-label={`${displayName} usage`}
            aria-busy={refreshing ? 'true' : undefined}
            use:accountNotches={'.upstream-account--compact'}
          >
            {#each parts as { provider, state, error, displayName, rows, upstream } (provider.id)}
              {@const tokensOnly = isSub2ApiSubscription(state?.snapshot)}
              {#if error}
                <div class="provider-error-row">
                  <span class="provider-error-row__icon" aria-hidden="true"
                    ><Icon name="warning" size={12} strokeWidth={2} /></span
                  >
                  <span class="provider-error-row__message" role="alert">{error}</span>
                  <span class="provider-error-row__actions">
                    {#if (catalog.supportsApiKeyConfiguration(provider.id) || catalog.supportsConnectionConfiguration(provider.id)) && (state.errorKind === 'authentication' || state.errorKind === 'permission' || state.errorKind === 'credentialStorage')}
                      <button
                        type="button"
                        aria-label={`Configure ${displayName}`}
                        onclick={() =>
                          server === null
                            ? onOpenProviderCustomize(provider.id)
                            : onOpenServerCustomize(server)}>Configure</button
                      >
                    {/if}
                    <button
                      type="button"
                      aria-label={`${state.refreshing ? 'Retrying' : 'Retry'} ${displayName}`}
                      aria-disabled={state.refreshing}
                      onclick={(event) => void retryProvider(event, provider.id, state.refreshing)}
                      >{state.refreshing ? 'Retrying…' : 'Retry'}</button
                    >
                  </span>
                </div>
              {/if}
              {#each rows as { snapshot, accountId, upstreamAccountName, alwaysRows, demandRows, hasDemandSection, links, key, expanded } (key)}
                {@const compact = Boolean(accountId) && (upstream !== undefined || rows.length > 1)}
                {@const ownsCardLinks = linksInLastAccount && key === lastAccount?.key}
                {@const rowLinks = !multiAccount ? links : ownsCardLinks ? cardLinks!.links : []}
                {@const rowLinksProvider = ownsCardLinks ? cardLinks!.providerId : provider.id}
                {@const rowHasDemandSection = multiAccount
                  ? demandRows.some((row) => row.visible)
                  : hasDemandSection}
                <section
                  class:upstream-account={Boolean(accountId)}
                  class:upstream-account--compact={compact}
                  data-account-id={accountId}
                  data-account-provider={accountId ? provider.id : undefined}
                  aria-label={upstreamAccountName ?? `${displayName} metrics`}
                  transition:slide={springMotion(reducedMotion)}
                  oncontextmenu={(event) => {
                    event.stopPropagation();
                    openProviderMenu(event, provider.id, accountId);
                  }}
                >
                  {#if compact}
                    <div class="upstream-account-header">
                      {#if upstream}<span
                          class="upstream-account-mark"
                          data-tooltip={cliProxyApiUpstreamLabel(upstream)}
                          ><ProviderIcon providerId={upstream} size={13} /><span class="sr-only"
                            >{cliProxyApiUpstreamLabel(upstream)}</span
                          ></span
                        >{/if}
                      <h2 class="upstream-account-name" title={upstreamAccountName}>
                        {upstreamAccountName}
                      </h2>
                      {#if snapshot.plan}<span class="plan">{snapshot.plan}</span>{/if}
                    </div>
                  {/if}
                  {#each snapshot.notices as notice (notice.id)}
                    <ProviderNoticeRow {notice} />
                  {/each}
                  {#each alwaysRows as row (row.key)}
                    <div
                      class="metric-render-block"
                      class:metric-render-block--content-morph={demandMorphing}
                      animate:flip={reorderFlip(reducedMotion || demandMorphing)}
                    >
                      {#if row.visible}
                        <div
                          class="metric-morph-slot"
                          transition:slide={springMotion(reducedMotion)}
                        >
                          {#if row.scopeHeading}
                            <div
                              class="usage-scope-heading"
                              role="heading"
                              aria-level="3"
                              transition:slide={springMotion(reducedMotion)}
                            >
                              <span>{PROVIDER_USAGE_SCOPE_LABELS[row.scopeHeading]}</span>
                            </div>
                          {/if}
                          <div
                            class="metric-context-target"
                            class:metric-context-target--content-morph={demandMorphing}
                            data-reorder-group={row.reorderable
                              ? `dashboard-metrics:${key}`
                              : undefined}
                            data-reorder-id={row.reorderable ? row.metric.id : undefined}
                            role="group"
                            aria-label={`${metricRowLabel(row)} options`}
                            use:pointerReorder={{
                              id: row.metric.id,
                              group: `dashboard-metrics:${key}`,
                              label: metricRowLabel(row),
                              disabled: !row.reorderable,
                              touchGripOnly: true,
                              onReorder: (targetId) =>
                                reorderMetricToTarget(row.metric.id, provider.id, targetId),
                              onStart: onReorderStart,
                              onEnd: onReorderEnd,
                            }}
                            oncontextmenu={(event) =>
                              openMetricMenu(event, provider.id, row.metric.id)}
                          >
                            {#if row.reorderable}
                              <button
                                class="metric-reorder-handle"
                                data-reorder-handle
                                data-reorder-touch-handle
                                type="button"
                                aria-label={`Move ${metricDefinition(row.metric.id)?.label ?? row.metric.id}`}
                                aria-describedby="reorder-instructions"
                                aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"
                                ><Icon name="grip-lines" size={13} strokeWidth={2} /></button
                              >
                            {/if}
                            <MetricRenderer
                              layout={row.metric}
                              {snapshot}
                              {settings}
                              {now}
                              {catalog}
                              viewMode={usageViewMode}
                              usageScope={row.usageScope}
                              {tokensOnly}
                              {reducedMotion}
                              {compact}
                              {onSettingsChange}
                            />
                          </div>
                        </div>
                      {/if}
                    </div>
                  {/each}
                  {#if rowHasDemandSection}
                    <div class="demand-section-slot" transition:slide={springMotion(reducedMotion)}>
                      <button
                        class="demand-divider"
                        data-reorder-group={`dashboard-metrics:${key}`}
                        data-reorder-id="section:onDemand"
                        type="button"
                        aria-expanded={expanded}
                        aria-label={expanded ? 'Show less' : 'Show more'}
                        onclick={() => toggleDemandMetrics(provider, key, accountId)}
                      >
                        <Icon
                          name={expanded ? 'chevron-up' : 'chevron-down'}
                          size={10}
                          strokeWidth={2.2}
                        />
                      </button>
                      {#if expanded}
                        <div class="demand-metrics" transition:slide={springMotion(reducedMotion)}>
                          {#each demandRows as row (row.key)}
                            <div
                              class="metric-render-block"
                              class:metric-render-block--content-morph={demandMorphing}
                              animate:flip={reorderFlip(reducedMotion || demandMorphing)}
                            >
                              {#if row.visible}
                                <div
                                  class="metric-morph-slot"
                                  transition:slide={springMotion(reducedMotion)}
                                >
                                  {#if row.scopeHeading}
                                    <div
                                      class="usage-scope-heading"
                                      role="heading"
                                      aria-level="3"
                                      transition:slide={springMotion(reducedMotion)}
                                    >
                                      <span>{PROVIDER_USAGE_SCOPE_LABELS[row.scopeHeading]}</span>
                                    </div>
                                  {/if}
                                  <div
                                    class="metric-context-target"
                                    class:metric-context-target--content-morph={demandMorphing}
                                    data-reorder-group={row.reorderable
                                      ? `dashboard-metrics:${key}`
                                      : undefined}
                                    data-reorder-id={row.reorderable ? row.metric.id : undefined}
                                    role="group"
                                    aria-label={`${metricRowLabel(row)} options`}
                                    use:pointerReorder={{
                                      id: row.metric.id,
                                      group: `dashboard-metrics:${key}`,
                                      label: metricRowLabel(row),
                                      disabled: !row.reorderable,
                                      touchGripOnly: true,
                                      onReorder: (targetId) =>
                                        reorderMetricToTarget(row.metric.id, provider.id, targetId),
                                      onStart: onReorderStart,
                                      onEnd: onReorderEnd,
                                    }}
                                    oncontextmenu={(event) =>
                                      openMetricMenu(event, provider.id, row.metric.id)}
                                  >
                                    {#if row.reorderable}
                                      <button
                                        class="metric-reorder-handle"
                                        data-reorder-handle
                                        data-reorder-touch-handle
                                        type="button"
                                        aria-label={`Move ${metricDefinition(row.metric.id)?.label ?? row.metric.id}`}
                                        aria-describedby="reorder-instructions"
                                        aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"
                                        ><Icon
                                          name="grip-lines"
                                          size={13}
                                          strokeWidth={2}
                                        /></button
                                      >
                                    {/if}
                                    <MetricRenderer
                                      layout={row.metric}
                                      {snapshot}
                                      {settings}
                                      {now}
                                      {catalog}
                                      viewMode={usageViewMode}
                                      usageScope={row.usageScope}
                                      {tokensOnly}
                                      {reducedMotion}
                                      {compact}
                                      {onSettingsChange}
                                    />
                                  </div>
                                </div>
                              {/if}
                            </div>
                          {/each}
                          {#if rowLinks.length > 0}
                            <ProviderLinks
                              links={rowLinks}
                              onOpen={(linkIndex) =>
                                onOpenProviderLink(rowLinksProvider, linkIndex)}
                            />
                          {/if}
                        </div>
                      {/if}
                    </div>
                  {/if}
                </section>
              {/each}
            {/each}
            {#if cardLinks && !linksInLastAccount}
              <ProviderLinksExpander
                providerId={cardLinks.providerId}
                links={cardLinks.links}
                expanded={cardLinksExpansion.get(slotKey) ?? parts[0].provider.expanded}
                {reducedMotion}
                onToggle={() => toggleCardLinks(slotKey, parts[0].provider.expanded)}
                onOpen={(linkIndex) => onOpenProviderLink(cardLinks.providerId, linkIndex)}
              />
            {/if}
          </section>
        </section>
      </div>
    {/if}
  </div>
{/each}

{#if enabledProviders.length === 0}
  <section class="empty-dashboard">
    <span>Turn on Customize to choose what to show.</span>
  </section>
{/if}

<style>
  .provider-section:focus-visible {
    border-radius: 9px;
    outline: 2px solid var(--meter-fill);
    outline-offset: 2px;
  }

  :global {
    .provider-header {
      display: flex;
      min-height: 28px;
      align-items: center;
      gap: 7px;
      padding: 0 4px 4px 2px;
    }

    .provider-header h1 {
      min-width: 0;
      margin: 0;
      overflow: hidden;
      font-size: 14px;
      font-weight: 650;
      letter-spacing: -0.01em;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    /* Several accounts share one card: each is a short block under its own name,
       ending in the same arrow as a single card. */
    .upstream-account--compact {
      padding-top: 6px;
    }

    /* Room under an account that does not end in an arrow. */
    .upstream-account--compact:not(:has(> .demand-section-slot)) {
      padding-bottom: 4px;
    }

    .upstream-account--compact ~ .upstream-account--compact {
      margin-top: 8px;
    }

    /* The card stays one surface, pinched in on both sides where one account meets the
       next (see accountNotches). The surface moves to a layer under the content, so the
       notches cut only the surface, never what sits on it. */
    .provider-card.provider-card--notched {
      position: relative;
      isolation: isolate;
      background: none;
    }

    .provider-card--notched::before {
      position: absolute;
      z-index: -1;
      inset: 0;
      border-radius: inherit;
      background: var(--card);
      content: '';
      -webkit-mask: var(--account-notches, none);
      mask: var(--account-notches, none);
      -webkit-mask-composite: source-in;
      mask-composite: intersect;
    }

    .upstream-account-header {
      display: flex;
      min-height: 22px;
      align-items: center;
      gap: 6px;
      padding: 0 14px 3px;
    }

    .upstream-account-mark {
      display: inline-flex;
      flex: none;
      color: var(--text);
    }

    .upstream-account-name {
      min-width: 0;
      flex: 1 1 auto;
      margin: 0;
      overflow: hidden;
      color: var(--text);
      font-size: 13px;
      font-weight: 650;
      letter-spacing: -0.01em;
      line-height: 16px;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    .upstream-account-header .plan {
      flex: none;
      padding: 2px 6px;
      border-radius: 999px;
      color: var(--secondary);
      background: var(--button-hover);
      font-size: 10px;
      font-weight: 600;
      line-height: 12px;
    }

    /* Other metrics of an account speak at the same size as its quotas. */
    .upstream-account--compact .metric:not(.quota-line) {
      padding-top: 5px;
      padding-bottom: 5px;
    }

    .upstream-account--compact .trend-row {
      padding: 4px 14px 5px;
    }

    .upstream-account--compact .value-row {
      padding: 4px 14px;
    }

    .upstream-account--compact .trend-row > strong,
    .upstream-account--compact .value-row > span:first-child {
      color: var(--secondary);
      font-weight: 500;
    }

    .plan {
      color: var(--secondary);
      font-size: 11px;
      line-height: 1;
      white-space: nowrap;
    }

    .status-badge {
      padding: 2px 6px;
      border-radius: 999px;
      color: var(--warning);
      background: var(--warning-bg);
      font-size: 9px;
      font-weight: 650;
      text-transform: uppercase;
      letter-spacing: 0.04em;
    }

    .provider-mark {
      display: grid;
      margin-left: auto;
      color: var(--secondary);
      place-items: center;
    }

    .provider-status-slot {
      display: grid;
      width: 16px;
      height: 18px;
      flex: 0 0 16px;
      margin-left: auto;
      opacity: 0;
      place-items: center;
    }

    .provider-status-slot.active {
      opacity: 1;
    }

    .provider-header .provider-mark {
      margin-left: 0;
    }

    .provider-warning,
    .provider-refreshing {
      display: grid;
      width: 16px;
      height: 18px;
      flex: 0 0 16px;
      place-items: center;
    }

    .provider-warning {
      color: var(--warning);
      cursor: help;
    }

    .provider-refreshing {
      color: var(--secondary);
      animation: spin 900ms linear infinite;
    }

    .drag-grip {
      display: grid;
      width: 8px;
      grid-template-columns: repeat(2, 2px);
      grid-template-rows: repeat(3, 2px);
      gap: 2px;
      opacity: 0.6;
    }

    .drag-grip i {
      width: 2px;
      height: 2px;
      border-radius: 50%;
      background: var(--tertiary);
    }

    .provider-card {
      padding: 5px 12px;
      border-radius: 12px;
      background: var(--card);
    }

    .provider-error-row {
      display: grid;
      grid-template-columns: 14px minmax(0, 1fr) auto;
      align-items: center;
      gap: 7px;
      padding: 7px 0;
      border-bottom: 1px solid var(--separator);
      color: var(--text);
      font-size: 10px;
      line-height: 1.3;
    }

    .provider-error-row__icon {
      display: grid;
      color: var(--warning);
      place-items: center;
    }

    .provider-error-row__message {
      min-width: 0;
      overflow-wrap: anywhere;
    }

    .provider-error-row__actions {
      display: flex;
      gap: 4px;
    }

    .provider-error-row button {
      padding: 3px 6px;
      border: 1px solid var(--separator);
      border-radius: 5px;
      color: var(--text);
      background: transparent;
      font: inherit;
      font-weight: 600;
      cursor: pointer;
    }

    .provider-error-row button:hover {
      background: var(--button-hover);
    }

    .demand-divider {
      display: grid;
      width: 100%;
      min-height: 24px;
      padding: 5px 14px;
      border: 0;
      color: var(--secondary);
      background: none;
      cursor: pointer;
      place-items: center;
    }

    .usage-scope-heading {
      display: flex;
      align-items: center;
      gap: 8px;
      padding: 7px 14px 2px;
      color: var(--secondary);
      font-size: 10px;
      font-weight: 650;
      line-height: 12px;
    }

    .usage-scope-heading::after {
      height: 1px;
      flex: 1;
      background: var(--separator);
      content: '';
    }

    .provider-reorder-shell--content-morph,
    .metric-render-block--content-morph,
    .metric-context-target--content-morph {
      transform: none !important;
    }

    .detection-card {
      position: relative;
      display: grid;
      grid-template-columns: 1fr auto;
      gap: 8px;
      margin-bottom: 10px;
      padding: 10px 28px 10px 11px;
      border-radius: 11px;
      background: color-mix(in srgb, var(--provider) 11%, var(--card));
    }

    .hint-card {
      position: relative;
      display: grid;
      grid-template-columns: auto 1fr;
      gap: 3px 10px;
      margin-bottom: 14px;
      padding: 11px 32px 11px 12px;
      border-radius: 12px;
      background: var(--card);
    }

    .hint-card__icon {
      display: grid;
      width: 22px;
      height: 22px;
      grid-row: 1 / span 2;
      color: var(--meter-fill);
      place-items: center;
    }

    .hint-card > div {
      display: flex;
      min-width: 0;
      flex-direction: column;
      gap: 2px;
    }

    .hint-card strong {
      font-size: 12px;
    }

    .hint-card span {
      color: var(--secondary);
      font-size: 10px;
      line-height: 13px;
    }

    .update-actions button {
      width: fit-content;
      padding: 4px 8px;
      border: 0;
      border-radius: 6px;
      color: var(--text);
      background: var(--button-hover);
      font-size: 10px;
    }

    .hint-card > .update-actions {
      display: flex;
      grid-column: 2;
      align-items: center;
      flex-direction: row;
      gap: 6px;
      margin-top: 5px;
    }

    .update-actions .update-primary-action {
      color: white;
      background: var(--meter-fill);
      font-weight: 600;
    }

    .update-actions .update-release-action {
      color: var(--secondary);
      background: transparent;
    }

    .update-actions .update-release-action:hover,
    .update-actions .update-release-action:focus-visible {
      color: var(--text);
      background: var(--button-hover);
    }

    .hint-card__dismiss {
      position: absolute;
      top: 5px;
      right: 6px;
      display: grid;
      width: 20px;
      height: 20px;
      padding: 0;
      border: 0;
      border-radius: 5px;
      color: var(--secondary);
      background: transparent;
      cursor: pointer;
      place-items: center;
    }

    .hint-card__dismiss:hover,
    .hint-card__dismiss:focus-visible,
    .detection-card .dismiss:hover,
    .detection-card .dismiss:focus-visible {
      outline: none;
      color: var(--text);
      background: var(--button-hover);
    }

    .update-notes {
      margin-top: 3px;
      color: var(--secondary);
      font-size: 9px;
      line-height: 12px;
    }

    .update-notes summary {
      width: fit-content;
      color: var(--secondary);
      cursor: pointer;
      font-size: 10px;
    }

    .update-notes p {
      max-height: 72px;
      margin: 5px 0 0;
      padding-right: 3px;
      overflow-y: auto;
      white-space: pre-line;
    }

    .update-error {
      gap: 1px;
      margin-top: 4px;
      padding: 6px 7px;
      border-radius: 7px;
      color: var(--error);
      background: var(--error-bg);
    }

    .update-error strong {
      font-size: 10px;
    }

    .update-error small {
      color: var(--error);
      font-size: 9px;
      line-height: 12px;
    }

    .update-progress {
      height: 4px;
      margin-top: 4px;
      overflow: hidden;
      border-radius: 999px;
      background: var(--meter-track);
    }

    .update-progress span {
      display: block;
      min-width: 8%;
      height: 100%;
      border-radius: inherit;
      background: var(--meter-fill);
      transition: width 160ms ease;
    }

    .detection-card div {
      display: flex;
      min-width: 0;
      flex-direction: column;
      gap: 2px;
    }

    .detection-card strong {
      font-size: 12px;
    }

    .detection-card span {
      color: var(--secondary);
      font-size: 10px;
      line-height: 14px;
    }

    .detection-card button {
      align-self: center;
      padding: 4px 8px;
      border: 0;
      border-radius: 6px;
      color: white;
      background: var(--provider);
      font-size: 10px;
      cursor: pointer;
    }

    .detection-card .dismiss {
      position: absolute;
      top: 4px;
      right: 4px;
      display: grid;
      width: 20px;
      height: 20px;
      padding: 0;
      border: 0;
      border-radius: 5px;
      color: var(--secondary);
      background: transparent;
      cursor: pointer;
      place-items: center;
    }

    .empty-dashboard {
      display: flex;
      min-height: 0;
      align-items: center;
      justify-content: center;
      padding: 24px 16px;
      color: var(--secondary);
      text-align: center;
    }

    .empty-dashboard strong {
      color: var(--text);
      font-size: 13px;
    }

    .empty-dashboard span {
      width: 100%;
      font-size: 12px;
    }

    .warning {
      margin: 9px 2px 0;
    }

    .provider-header {
      min-height: 24px;
      gap: 6px;
      margin-bottom: 4px;
      padding: 0 4px 2px 2px;
      cursor: grab;
    }

    .provider-header:active {
      cursor: grabbing;
    }

    .provider-header h1 {
      font-size: 14px;
      font-weight: 600;
      letter-spacing: 0;
    }

    .status-badge {
      padding: 0;
      color: var(--tertiary);
      background: transparent;
      font-size: 11px;
      font-weight: 400;
      text-transform: none;
      letter-spacing: 0;
    }

    .provider-mark {
      width: 16px;
      height: 16px;
      color: var(--text);
    }

    .drag-grip {
      width: 7px;
      grid-template-columns: repeat(2, 1.75px);
      grid-template-rows: repeat(3, 1.75px);
      gap: 2px;
      opacity: 1;
    }

    .drag-grip i {
      width: 1.75px;
      height: 1.75px;
    }

    .provider-card {
      padding: 5px 8px;
      border: 0;
      border-radius: 12px;
    }

    .detection-card {
      margin-bottom: 14px;
      padding: 10px 30px 10px 12px;
      border-radius: 12px;
      background: var(--card);
    }

    .detection-card button {
      color: var(--text);
      background: var(--button-hover);
    }

    .detection-card .dismiss {
      color: var(--secondary);
      background: transparent;
    }

    .metric-context-target {
      position: relative;
      cursor: grab;
    }

    .metric-context-target:active {
      cursor: grabbing;
    }

    .metric-reorder-handle {
      position: absolute;
      top: 50%;
      left: -7px;
      z-index: 2;
      display: grid;
      width: 18px;
      height: 24px;
      padding: 0;
      border: 0;
      border-radius: 8px;
      color: var(--tertiary);
      background: color-mix(in srgb, var(--card) 88%, transparent);
      opacity: 0;
      cursor: grab;
      transform: translateY(-50%);
      place-items: center;
      transition: opacity 140ms ease;
    }

    .metric-context-target:hover > .metric-reorder-handle {
      opacity: 0.82;
    }

    @keyframes spin {
      to {
        transform: rotate(360deg);
      }
    }
  }
</style>
