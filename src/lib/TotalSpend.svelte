<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { Tween } from 'svelte/motion';
  import { slide } from 'svelte/transition';
  import { clampFixedPopoverTop, computeFixedPopoverTop } from './floatingPosition';
  import Icon from './Icon.svelte';
  import { springMotion, verticalSlide } from './motion';
  import { sub2ApiUpstreams } from './sub2ApiUpstreams';
  import { formatSpendValue, totalSpendRingCenter } from './metricFormat';
  import { popupMenu } from './nativeMenu';
  import SelectMenu from './SelectMenu.svelte';
  import { dashboardKeyshortcuts } from './dashboardShortcuts';
  import type { ProviderCatalogIndex } from './metrics';
  import { TOTAL_SPEND_GEOMETRY } from './shareCard';
  import {
    interpolateSpendRingArcs,
    ringSectorPath,
    spendRingArcs,
    type SpendRingArc,
  } from './spendRing';
  import {
    emptySpendMessage,
    projectSpend,
    SPEND_SCOPE_LABELS,
    type SpendProjection,
    type SpendSlice,
  } from './totalSpend';
  import {
    OTHERS_SPEND_ID,
    UNPRICED_OTHERS_SPEND_ID,
    providerSpendColorVariable,
  } from './providerIconPaths';
  import type { AppSettings, UsageHistories, UsagePeriod, UsageViewMode } from './types';

  interface Props {
    providers: Array<{ id: string; usageHistories: UsageHistories }>;
    settings: AppSettings;
    catalog: ProviderCatalogIndex;
    viewMode: UsageViewMode;
    reducedMotion?: boolean;
    onViewModeChange: (mode: UsageViewMode) => void;
    onChange: (settings: AppSettings) => void;
    onShare: (projections: SpendProjection[]) => boolean | Promise<boolean>;
  }
  let {
    providers,
    settings,
    catalog,
    viewMode,
    reducedMotion = false,
    onViewModeChange,
    onChange,
    onShare,
  }: Props = $props();
  const keyshortcuts = dashboardKeyshortcuts();
  const providerDisplayName = (id: string) => {
    if (id === OTHERS_SPEND_ID) return 'Others';
    if (id === UNPRICED_OTHERS_SPEND_ID) return 'Others (unpriced)';
    return catalog.resolvedDisplayName(id, settings.providerNames);
  };
  const renderedScopes = $derived(
    viewMode === 'all' ? (['localDevice', 'account'] as const) : [viewMode],
  );
  const projections = $derived(
    renderedScopes.map((scope) =>
      projectSpend(providers, settings.totalSpendPeriod, settings.totalSpendMetric, scope),
    ),
  );
  const localProjection = $derived(
    projections.find((projection) => projection.scope === 'localDevice') ?? null,
  );
  const accountProjection = $derived(
    projections.find((projection) => projection.scope === 'account') ?? null,
  );
  // Each scope's ring sweeps its slices to the new shares when the period or data changes.
  // A scope that has just come into view shows its ring as-is; its section slides in instead.
  const ringTweens: Record<SpendProjection['scope'], Tween<SpendRingArc[]>> = {
    localDevice: new Tween<SpendRingArc[]>([], { interpolate: interpolateSpendRingArcs }),
    account: new Tween<SpendRingArc[]>([], { interpolate: interpolateSpendRingArcs }),
  };
  let ringScopesShown: SpendProjection['scope'][] = [];
  $effect.pre(() => {
    const motion = springMotion(reducedMotion);
    for (const projection of projections) {
      const arcs = spendRingArcs(projection.slices);
      const animate = ringScopesShown.includes(projection.scope);
      untrack(
        () => void ringTweens[projection.scope].set(arcs, animate ? motion : { duration: 0 }),
      );
    }
    ringScopesShown = projections.map((projection) => projection.scope);
  });
  function dividerSlide(
    node: Element,
    params: { duration: number; easing: (t: number) => number },
  ) {
    const style = getComputedStyle(node);
    const height = Number.parseFloat(style.height) || 0;
    const marginTop = Number.parseFloat(style.marginTop) || 0;
    const marginBottom = Number.parseFloat(style.marginBottom) || 0;
    return {
      ...params,
      css: (t: number) => {
        const progress = Math.max(0, t);
        return (
          'overflow: hidden;' +
          `opacity: ${Math.min(1, progress)};` +
          `height: ${progress * height}px;` +
          `margin-top: ${progress * marginTop}px;` +
          `margin-bottom: ${progress * marginBottom}px;` +
          'min-height: 0;'
        );
      },
    };
  }
  const inclusionNote = $derived(
    viewMode === 'all'
      ? `${scopeNote('localDevice')} ${scopeNote('account')}`
      : scopeNote(viewMode),
  );
  const periodIndex = $derived(
    settings.totalSpendPeriod === 'today' ? 0 : settings.totalSpendPeriod === 'yesterday' ? 1 : 2,
  );
  function display(value: number | null) {
    if (value === null) return '—';
    return formatSpendValue(value, settings.totalSpendMetric);
  }
  function providerSpendColor(providerId: string) {
    return `var(${providerSpendColorVariable(providerId, $sub2ApiUpstreams[providerId])}, var(--provider))`;
  }
  function ringCenter(value: number | null) {
    if (value === null) return { primary: '—', unit: '' };
    return totalSpendRingCenter(value, settings.totalSpendMetric);
  }
  function centerTooltip(projection: SpendProjection) {
    const value = projection.centerValue;
    if (value === null) return undefined;
    const exact = formatSpendValue(value, settings.totalSpendMetric, 'full');
    if (projection.costEstimated && settings.totalSpendMetric !== 'tokens') {
      return `${exact} · Estimated locally, so it may be off`;
    }
    return exact;
  }
  const billingDollars = new Intl.NumberFormat('en-US', {
    style: 'currency',
    currency: 'USD',
    maximumFractionDigits: 6,
  });
  function billingAmount(value: number) {
    return value > 0 && value < 0.000001 ? '<$0.000001' : billingDollars.format(value);
  }
  function billingLines(slice: SpendSlice) {
    const lines: string[] = [];
    const metric = settings.totalSpendMetric;
    for (const row of slice.otherBilling ?? []) {
      const name = 'model' in row ? row.model : providerDisplayName(row.providerId);
      if (metric === 'tokens') {
        lines.push(`${name}\n${formatSpendValue(row.tokens, 'tokens', 'full')} tokens`);
      } else if (slice.id === UNPRICED_OTHERS_SPEND_ID) {
        if (row.tokens > row.pricedTokens) {
          lines.push(
            `${name}\n${metric === 'cost' ? 'Cost unavailable' : 'Cost/MTok unavailable'}`,
          );
        }
      } else if (row.estimatedCostUsd !== null) {
        const value =
          metric === 'cost'
            ? row.estimatedCostUsd
            : row.pricedTokens > 0
              ? (row.estimatedCostUsd * 1_000_000) / row.pricedTokens
              : null;
        const amount =
          value === null
            ? 'Cost/MTok unavailable'
            : `${row.costEstimated ? '≈ ' : ''}${billingAmount(value)}${metric === 'costPerMillion' ? '/MTok' : ''}`;
        lines.push(`${name}\n${amount}`);
      }
    }
    return lines;
  }
  function selectedUsageValue(row: UsagePeriod) {
    const metric = settings.totalSpendMetric;
    if (metric === 'tokens') return row.tokens;
    if (metric === 'cost') return row.estimatedCostUsd;
    return row.estimateComplete && row.tokens > 0 && row.estimatedCostUsd !== null
      ? (row.estimatedCostUsd * 1_000_000) / row.tokens
      : null;
  }
  function usageAmount(row: UsagePeriod) {
    const metric = settings.totalSpendMetric;
    const value = selectedUsageValue(row);
    if (metric === 'tokens') return `${formatSpendValue(row.tokens, 'tokens', 'full')} tokens`;
    if (value === null) return `${metric === 'cost' ? 'Cost' : 'Cost/MTok'} unavailable`;
    return `${row.costEstimated ? '≈ ' : ''}${billingAmount(value)}${metric === 'costPerMillion' ? '/MTok' : ''}${row.estimateComplete ? '' : ' (partial)'}`;
  }
  function sourceLines(slice: SpendSlice) {
    const rows = [...(slice.period.sourceBreakdown ?? [])];
    rows.sort((a, b) => {
      return (
        (selectedUsageValue(b) ?? -1) - (selectedUsageValue(a) ?? -1) ||
        a.source.localeCompare(b.source)
      );
    });
    return rows.map((row) => {
      const source = row.source.trim().toLowerCase();
      const name = source === 'grok cli' ? 'grok build' : source.replace(/\s+cli$/, '');
      return `${name}\n${usageAmount(row)}`;
    });
  }
  let hoveredBilling = $state<string | null>(null);
  let hoveredPoint = $state<{ x: number; y: number } | null>(null);
  let legendBilling = $state<string | null>(null);
  let billingTooltipTop = $state(8);
  let billingTooltipLeft = $state(8);
  let legendHideTimer: ReturnType<typeof setTimeout> | undefined;
  const openBillingKey = $derived(hoveredBilling ?? legendBilling);
  const billingRowNodes = new Map<string, HTMLElement>();
  const billingTooltipNodes = new Map<string, HTMLElement>();
  const chartId = $props.id();

  function registerNode(node: HTMLElement, params: { map: Map<string, HTMLElement>; key: string }) {
    let current = params;
    current.map.set(current.key, node);
    return {
      update(next: { map: Map<string, HTMLElement>; key: string }) {
        if (current.key !== next.key || current.map !== next.map) {
          if (current.map.get(current.key) === node) current.map.delete(current.key);
          current = next;
          current.map.set(current.key, node);
        }
      },
      destroy() {
        if (current.map.get(current.key) === node) current.map.delete(current.key);
      },
    };
  }

  // Legend rows that change places slide to their new spot. Rows that come and go open and
  // close in flow, so the legend and the ring centred beside it move with them; Svelte's
  // animate:flip would instead lift leaving rows out of flow and snap the card's height.
  const legendFlips = new WeakMap<HTMLElement, Animation>();
  let legendTopsBefore = new Map<string, number>();
  $effect.pre(() => {
    void projections;
    legendTopsBefore = new Map(
      [...billingRowNodes].map(([key, node]) => [key, node.getBoundingClientRect().top]),
    );
  });
  $effect(() => {
    void projections;
    const before = legendTopsBefore;
    const motion = springMotion(untrack(() => reducedMotion));
    if (motion.duration === 0 || before.size === 0) return;
    // Wait for entering rows to take their collapsed starting height.
    void tick().then(() => {
      const moves: Array<[HTMLElement, number]> = [];
      for (const [key, node] of billingRowNodes) {
        const top = before.get(key);
        if (top === undefined || typeof node.animate !== 'function') continue;
        legendFlips.get(node)?.cancel();
        moves.push([node, top]);
      }
      for (const [node, top] of moves) {
        const delta = top - node.getBoundingClientRect().top;
        if (Math.abs(delta) < 0.5) continue;
        const steps = Math.max(1, Math.ceil(motion.duration / (1000 / 60)));
        const animation = node.animate(
          Array.from({ length: steps + 1 }, (_, step) => ({
            transform: `translateY(${delta * (1 - motion.easing(step / steps))}px)`,
          })),
          { duration: motion.duration, easing: 'linear' },
        );
        legendFlips.set(node, animation);
        animation.onfinish = () => {
          if (legendFlips.get(node) === animation) legendFlips.delete(node);
        };
      }
    });
  });

  function billingKeyFor(scope: SpendProjection['scope'], id: string) {
    return `${scope}:${id}`;
  }

  function clearLegendHideTimer() {
    if (legendHideTimer !== undefined) {
      clearTimeout(legendHideTimer);
      legendHideTimer = undefined;
    }
  }

  function openLegendBilling(key: string) {
    clearLegendHideTimer();
    legendBilling = key;
  }

  function scheduleLegendBillingHide(key: string) {
    clearLegendHideTimer();
    legendHideTimer = setTimeout(() => {
      legendHideTimer = undefined;
      if (legendBilling === key) legendBilling = null;
    }, 150);
  }

  function dismissBillingTooltips() {
    clearLegendHideTimer();
    hoveredBilling = null;
    hoveredPoint = null;
    legendBilling = null;
  }

  function updateBillingTooltipPosition(key: string) {
    const row = billingRowNodes.get(key);
    const tip = billingTooltipNodes.get(key);
    if (!row) return;
    const height = tip && tip.offsetHeight > 0 ? tip.offsetHeight : 96;
    const width = tip && tip.offsetWidth > 0 ? tip.offsetWidth : 260;
    const maxLeft = Math.max(8, window.innerWidth - 8 - width);
    if (hoveredBilling === key && hoveredPoint) {
      const right = hoveredPoint.x + 12;
      const left = right + width <= window.innerWidth - 8 ? right : hoveredPoint.x - 12 - width;
      billingTooltipLeft = Math.round(Math.max(8, Math.min(left, maxLeft)));
      billingTooltipTop = clampFixedPopoverTop(
        hoveredPoint.y - height / 2,
        height,
        window.innerHeight,
      );
      return;
    }
    const rect = row.getBoundingClientRect();
    billingTooltipLeft = Math.round(Math.max(8, Math.min(rect.left, maxLeft)));
    billingTooltipTop = computeFixedPopoverTop(rect, height, window.innerHeight, {
      preferred: 'below',
      gap: 4,
    });
  }

  $effect(() => {
    const key = openBillingKey;
    if (!key) return;
    updateBillingTooltipPosition(key);
    void tick().then(() => {
      if (openBillingKey === key) updateBillingTooltipPosition(key);
    });
    const onScroll = (event: Event) => {
      const tip = billingTooltipNodes.get(key);
      if (event.target instanceof Node && tip?.contains(event.target)) return;
      dismissBillingTooltips();
    };
    window.addEventListener('scroll', onScroll, { capture: true, passive: true });
    window.addEventListener('resize', dismissBillingTooltips);
    return () => {
      window.removeEventListener('scroll', onScroll, { capture: true });
      window.removeEventListener('resize', dismissBillingTooltips);
    };
  });

  // A shortcut can switch the period, metric, or scope under the pointer. The hovered
  // slice may then unmount without a pointerleave, so its tooltip would reopen with it.
  $effect(() => {
    void [settings.totalSpendPeriod, settings.totalSpendMetric, viewMode];
    dismissBillingTooltips();
  });

  onDestroy(() => {
    clearLegendHideTimer();
  });
  function patch(patch: Partial<AppSettings>) {
    onChange({ ...settings, ...patch });
  }
  function joinNames(names: string[]) {
    if (names.length < 2) return names[0] ?? '';
    return `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;
  }
  function scopeNote(scope: SpendProjection['scope']) {
    const names = providers
      .filter((provider) => provider.usageHistories[scope])
      .map((provider) => providerDisplayName(provider.id));
    if (names.length === 0) {
      return scope === 'localDevice'
        ? 'No local-device history available.'
        : 'No account-wide history available.';
    }
    return scope === 'localDevice'
      ? `Local-device history from ${joinNames(names)}.`
      : `Account-wide history from ${joinNames(names)}.`;
  }
  function hasScopeHistory(scope: SpendProjection['scope']) {
    return providers.some((provider) => provider.usageHistories[scope]);
  }
  // Total Spend's actions live in its context menu, drawn by the system where
  // the pointer is.
  function openMenu(event: MouseEvent) {
    event.preventDefault();
    event.stopPropagation();
    void popupMenu([{ text: 'Share Screenshot', action: () => void onShare(projections) }], {
      x: event.clientX,
      y: event.clientY,
    }).catch(() => undefined);
  }
</script>

{#snippet scopeSection(projection: SpendProjection)}
  <section
    class="total-card__scope"
    class:total-card__scope--empty-history={projection.slices.length === 0 &&
      !hasScopeHistory(projection.scope)}
    aria-label={`${SPEND_SCOPE_LABELS[projection.scope]} Spend`}
    transition:slide={springMotion(reducedMotion)}
  >
    {#if viewMode === 'all'}
      <h2 transition:slide={springMotion(reducedMotion)}>
        {SPEND_SCOPE_LABELS[projection.scope]}
      </h2>
    {/if}
    {#if projection.slices.length === 0}
      <div class="total-card__empty" transition:verticalSlide={springMotion(reducedMotion)}>
        <span>{emptySpendMessage(settings.totalSpendMetric)}</span>
      </div>
    {:else}
      <div class="total-card__body" transition:verticalSlide={springMotion(reducedMotion)}>
        <div class="spend-ring">
          <svg
            viewBox={`0 0 ${TOTAL_SPEND_GEOMETRY.ringDiameter} ${TOTAL_SPEND_GEOMETRY.ringDiameter}`}
            shape-rendering="geometricPrecision"
            aria-hidden="true"
          >
            {#each ringTweens[projection.scope].current as segment (segment.id)}
              {@const segmentKey = billingKeyFor(projection.scope, segment.id)}
              <path
                role="presentation"
                class="spend-ring__segment"
                onpointerenter={(event) => {
                  clearLegendHideTimer();
                  legendBilling = null;
                  hoveredPoint = { x: event.clientX, y: event.clientY };
                  hoveredBilling = segmentKey;
                }}
                onpointerleave={() => {
                  if (hoveredBilling === segmentKey) hoveredBilling = null;
                }}
                d={ringSectorPath(segment, TOTAL_SPEND_GEOMETRY)}
                style={`--segment-color: ${providerSpendColor(segment.id)}`}
              />
            {/each}
          </svg>
          <div class="spend-ring__label" data-tooltip={centerTooltip(projection)}>
            <strong>{ringCenter(projection.centerValue).primary}</strong><span
              >{ringCenter(projection.centerValue).unit}</span
            >
          </div>
        </div>
        <div class="spend-legend">
          {#each projection.slices as provider (provider.id)}
            {@const billingKey = billingKeyFor(projection.scope, provider.id)}
            {@const hasSources =
              projection.scope === 'localDevice' && !!provider.period.sourceBreakdown?.length}
            {@const keyUsage =
              projection.scope === 'account' &&
              /^sub2api(?:@\d+)?$/.test(provider.id) &&
              $sub2ApiUpstreams[provider.id] &&
              $sub2ApiUpstreams[provider.id] !== 'subscription'
                ? provider.period.sourceBreakdown?.find((row) => row.source === 'This API key')
                : undefined}
            {@const tooltipId =
              provider.otherBilling || hasSources || keyUsage
                ? `${chartId}-${projection.scope}-${provider.id}`
                : undefined}
            <div
              class="spend-legend__row"
              class:spend-legend__billing={!!tooltipId}
              use:registerNode={{ map: billingRowNodes, key: billingKey }}
              transition:verticalSlide={springMotion(reducedMotion)}
            >
              {#if tooltipId}
                <button
                  type="button"
                  aria-describedby={tooltipId}
                  onmouseenter={() => openLegendBilling(billingKey)}
                  onmouseleave={() => scheduleLegendBillingHide(billingKey)}
                  onfocus={() => openLegendBilling(billingKey)}
                  onblur={() => {
                    if (legendBilling === billingKey) legendBilling = null;
                  }}
                  ><i style={`background: ${providerSpendColor(provider.id)}`}
                  ></i>{providerDisplayName(provider.id)}</button
                >
              {:else}
                <span
                  ><i style={`background: ${providerSpendColor(provider.id)}`}
                  ></i>{providerDisplayName(provider.id)}</span
                >
              {/if}<strong
                class:spend-legend__value--hidden={provider.showValue === false}
                aria-hidden={provider.showValue === false ? 'true' : undefined}
                >{display(provider.value)}</strong
              >
              {#if tooltipId}
                <div
                  id={tooltipId}
                  role="tooltip"
                  class="spend-billing-tooltip"
                  class:spend-billing-tooltip--open={openBillingKey === billingKey}
                  class:spend-billing-tooltip--from-segment={hoveredBilling === billingKey}
                  style={`top:${billingTooltipTop}px;left:${billingTooltipLeft}px`}
                  use:registerNode={{ map: billingTooltipNodes, key: billingKey }}
                  onmouseenter={() => openLegendBilling(billingKey)}
                  onmouseleave={() => scheduleLegendBillingHide(billingKey)}
                >
                  {#if keyUsage}
                    <div>{`This API key\n${usageAmount(keyUsage)}`}</div>
                  {/if}
                  {#if hasSources}
                    {#each sourceLines(provider) as line, index (index)}
                      <div>{line}</div>
                    {/each}
                  {/if}
                  {#each billingLines(provider) as line, index (index)}
                    <div>{line}</div>
                  {/each}
                </div>
              {/if}
            </div>
          {/each}
        </div>
      </div>
    {/if}
  </section>
{/snippet}

<section
  class="total-spend-section"
  aria-label="Total Spend"
  data-total-spend
  oncontextmenu={openMenu}
  style={`--total-card-padding-x:${TOTAL_SPEND_GEOMETRY.cardPaddingX}px;--total-card-padding-y:${TOTAL_SPEND_GEOMETRY.cardPaddingY}px;--total-switcher-height:${TOTAL_SPEND_GEOMETRY.switcherHeight}px;--total-period-size:${TOTAL_SPEND_GEOMETRY.periodFontSize}px;--total-body-gap:${TOTAL_SPEND_GEOMETRY.bodyGap}px;--total-legend-gap:${TOTAL_SPEND_GEOMETRY.legendGap}px;--total-ring-size:${TOTAL_SPEND_GEOMETRY.ringDiameter}px;--total-center-size:${TOTAL_SPEND_GEOMETRY.centerFontSize}px;--total-center-unit-size:${TOTAL_SPEND_GEOMETRY.centerUnitFontSize}px;--total-legend-size:${TOTAL_SPEND_GEOMETRY.legendFontSize}px;`}
>
  <div class="total-card__header">
    <div class="total-card__title">
      <SelectMenu
        label="Total Spend Metric"
        value={settings.totalSpendMetric}
        variant="title"
        options={[
          { value: 'cost', label: 'Cost' },
          { value: 'costPerMillion', label: 'Cost/MTok' },
          { value: 'tokens', label: 'Tokens' },
        ]}
        onChange={(value) => patch({ totalSpendMetric: value as AppSettings['totalSpendMetric'] })}
      />
      <span
        class="icon-button icon-button--plain total-card__info"
        data-tooltip={inclusionNote}
        aria-label={inclusionNote}
        role="img"><Icon name="about" size={13} strokeWidth={1.9} /></span
      >
    </div>
    <div class="total-card__actions">
      <SelectMenu
        label="Usage Scope"
        value={viewMode}
        variant="title"
        options={[
          { value: 'all', label: 'All' },
          { value: 'localDevice', label: 'Device' },
          { value: 'account', label: 'Accounts' },
        ]}
        onChange={(value) => onViewModeChange(value as UsageViewMode)}
        keyshortcuts={keyshortcuts?.view}
      />
    </div>
  </div>
  <div class="total-card">
    <div
      class="period-switcher"
      aria-label="Total Spend period"
      aria-keyshortcuts={keyshortcuts?.period}
    >
      <span
        class="period-switcher__selection"
        style={`transform: translateX(${periodIndex * 100}%)`}
        aria-hidden="true"
      ></span>
      {#each [['today', 'Today'], ['yesterday', 'Yesterday'], ['last30Days', '30 Days']] as option (option[0])}
        <button
          class:active={settings.totalSpendPeriod === option[0]}
          type="button"
          onclick={() => patch({ totalSpendPeriod: option[0] as AppSettings['totalSpendPeriod'] })}
          >{option[1]}</button
        >
      {/each}
    </div>
    <div class="total-card__scopes" class:total-card__scopes--all={viewMode === 'all'}>
      {#if localProjection}
        {@render scopeSection(localProjection)}
      {/if}
      {#if viewMode === 'all'}
        <div
          class="total-card__scope-divider"
          aria-hidden="true"
          transition:dividerSlide={springMotion(reducedMotion)}
        ></div>
      {/if}
      {#if accountProjection}
        {@render scopeSection(accountProjection)}
      {/if}
    </div>
  </div>
</section>

<style>
  :global {
    .total-card {
      margin-bottom: 12px;
      padding: 10px 11px;
      border-radius: 12px;
      background: var(--card);
    }

    .total-card__header,
    .total-card__body,
    .trend-heading {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
    }

    .period-switcher {
      position: relative;
      display: flex;
      padding: 2px;
      border-radius: 999px;
      background: var(--meter-track);
    }

    .period-switcher button {
      position: relative;
      z-index: 1;
      padding: 3px 6px;
      border: 0;
      border-radius: 5px;
      color: var(--secondary);
      background: transparent;
      font-size: 9px;
      cursor: pointer;
    }

    .period-switcher button.active {
      color: var(--text);
      background: transparent;
      box-shadow: none;
    }

    .period-switcher__selection {
      position: absolute;
      top: 3px;
      bottom: 3px;
      left: 3px;
      width: calc((100% - 6px) / 3);
      border-radius: 999px;
      background: var(--control);
      box-shadow: var(--control-shadow);
      transition: transform var(--motion-spring);
    }

    .total-card__body {
      justify-content: flex-start;
      padding-top: 10px;
    }

    .total-card__scopes {
      display: flex;
      flex-direction: column;
    }

    .total-card__scope-divider {
      height: 1px;
      margin: 8px 0;
      background: var(--separator);
    }

    .total-card__scope h2 {
      margin: 8px 0 0;
      color: var(--secondary);
      font-size: 10px;
      font-weight: 600;
    }

    .spend-ring {
      position: relative;
      display: grid;
      width: 74px;
      height: 74px;
      flex: 0 0 74px;
      place-items: center;
    }

    .spend-ring svg {
      position: absolute;
      width: 100%;
      height: 100%;
      overflow: visible;
    }

    .spend-ring__segment {
      fill: var(--segment-color);
      transition: fill 160ms ease;
    }

    .spend-ring__label {
      position: relative;
      z-index: 1;
      display: flex;
      align-items: center;
      justify-content: center;
      flex-direction: column;
    }

    .spend-ring strong {
      max-width: 48px;
      overflow: hidden;
      font-size: 13px;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    .spend-ring span,
    .spend-legend small {
      color: var(--secondary);
      font-size: 8px;
    }

    .spend-legend {
      display: grid;
      flex: 1;
      min-width: 0;
      grid-template-columns: minmax(0, 1fr);
      gap: 2px 8px;
      font-size: 11px;
    }

    .spend-legend__row {
      display: grid;
      grid-template-columns: minmax(0, 1fr) auto;
      align-items: center;
      gap: 8px;
    }

    .spend-legend__billing {
      position: relative;
    }

    .spend-legend__billing button {
      padding: 0;
      border: 0;
      color: inherit;
      background: none;
      font: inherit;
      text-align: left;
      cursor: help;
    }

    .spend-billing-tooltip {
      display: none;
      position: fixed;
      z-index: 100;
      width: max-content;
      max-width: min(260px, calc(100vw - 16px));
      max-height: 35vh;
      overflow: auto;
      padding: 6px 8px;
      border: 1px solid var(--separator);
      border-radius: 6px;
      color: var(--text);
      background: var(--tray);
      box-shadow: 0 5px 18px rgba(0, 0, 0, 0.24);
      font-size: 10px;
      line-height: 1.4;
      white-space: pre-line;
      overflow-wrap: anywhere;
    }

    .spend-billing-tooltip--open {
      display: grid;
      gap: 5px;
    }

    .spend-billing-tooltip--from-segment {
      pointer-events: none;
    }

    .spend-legend__row i {
      display: inline-block;
      width: 7px;
      height: 7px;
      margin-right: 5px;
      border-radius: 50%;
      background: var(--provider);
    }

    .spend-legend small {
      grid-column: 1 / -1;
    }

    .icon-button {
      display: grid;
      width: 30px;
      height: 30px;
      margin-left: 0;
      padding: 0;
      border: 0;
      border-radius: 50%;
      color: var(--secondary);
      background: transparent;
      cursor: default;
      place-items: center;
    }

    .icon-button:hover,
    .icon-button:focus-visible {
      color: var(--text);
      background: var(--button-hover);
    }

    .icon-button:focus-visible {
      outline: 2px solid var(--meter-fill);
      outline-offset: 2px;
    }

    @media (prefers-reduced-motion: no-preference) {
      .icon-button {
        transition:
          color 120ms ease,
          background-color 120ms ease;
      }
    }

    .total-spend-section {
      margin-bottom: 0;
    }

    .total-card__header {
      min-height: 24px;
      margin-bottom: 4px;
      padding: 0 4px 2px;
    }

    .total-card__title {
      display: flex;
      min-width: 0;
      align-items: center;
      gap: 4px;
    }

    .total-card__actions {
      display: flex;
      min-width: 0;
      align-items: center;
      gap: 4px;
    }

    .total-card__scope-label {
      max-width: 84px;
      overflow: hidden;
      color: var(--secondary);
      font-size: 9px;
      line-height: 20px;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    .select-menu.select-menu--title {
      font-size: 14px;
    }

    .select-menu--title .select-menu__trigger {
      min-height: 24px;
      gap: 4px;
      font-weight: 600;
      cursor: pointer;
    }

    .select-menu--title .select-menu__trigger:focus-visible {
      outline: 2px solid color-mix(in srgb, var(--meter-fill) 55%, transparent);
      outline-offset: 2px;
    }

    .select-menu--title .select-menu__label {
      color: inherit;
    }

    .select-menu--title .select-menu__stepper {
      width: auto;
      height: auto;
      flex: 0 0 auto;
      color: inherit;
      background: transparent;
    }

    .select-menu.select-menu--title:hover .select-menu__trigger {
      color: var(--meter-fill);
    }

    .select-menu.select-menu--title:hover .select-menu__stepper {
      background: transparent;
    }

    /* The scope pull-down reads as a quieter companion to the metric title. */
    .total-card__actions .select-menu.select-menu--title {
      font-size: 11px;
    }

    .total-card__actions .select-menu--title .select-menu__trigger {
      color: var(--secondary);
      font-weight: 500;
    }

    .total-card__actions .select-menu.select-menu--title:hover .select-menu__trigger {
      color: var(--meter-fill);
    }

    .total-card__header .icon-button--plain {
      width: 20px;
      height: 20px;
      flex: 0 0 20px;
      color: var(--secondary);
      cursor: pointer;
    }

    .total-card__header .total-card__info {
      width: 16px;
      height: 20px;
      flex-basis: 16px;
      cursor: help;
    }

    .total-card {
      margin: 0;
      padding: var(--total-card-padding-y) var(--total-card-padding-x);
    }

    .period-switcher {
      width: 100%;
      height: var(--total-switcher-height);
      padding: 3px;
      background: var(--meter-track);
    }

    .period-switcher button {
      min-height: 0;
      flex: 1;
      padding: 0 12px;
      font-size: var(--total-period-size);
      font-weight: 500;
    }

    .period-switcher button.active {
      font-weight: 600;
    }

    .total-card__body {
      gap: var(--total-legend-gap);
      padding-top: var(--total-body-gap);
    }

    .spend-ring {
      width: var(--total-ring-size);
      height: var(--total-ring-size);
      flex-basis: var(--total-ring-size);
      padding: 0;
    }

    .spend-ring strong {
      max-width: 68px;
      font-size: var(--total-center-size);
    }

    .spend-ring span {
      font-size: var(--total-center-unit-size);
    }

    /* Rows are spaced by their own padding rather than the grid gap, so a row that opens or
       closes brings its spacing with it instead of snapping the gap in or out. */
    .spend-legend {
      align-content: center;
      gap: 0 8px;
      margin: -3.5px 0;
      font-size: var(--total-legend-size);
    }

    .spend-legend__row {
      padding: 3.5px 0;
    }

    .spend-legend__row i {
      width: 8px;
      height: 8px;
      margin-right: 7px;
    }

    .spend-legend strong {
      color: var(--secondary);
      font-weight: 500;
      text-align: right;
    }

    .spend-legend__value--hidden {
      visibility: hidden;
    }

    .total-card__empty {
      display: flex;
      min-height: 36px;
      align-items: center;
      justify-content: center;
      flex-direction: column;
      gap: 8px;
      color: var(--secondary);
      font-size: 11px;
      text-align: center;
    }

    :root[data-density='compact'] .total-card {
      padding: 10px 12px;
    }

    :root[data-density='compact'] .period-switcher button {
      min-height: 21px;
      padding: 3px 10px;
    }

    :root[data-density='compact'] .total-card__body {
      gap: 14px;
      padding-top: 8px;
    }

    :root[data-density='compact'] .spend-ring {
      width: 88px;
      height: 88px;
      flex-basis: 88px;
    }

    :root[data-density='compact'] .spend-ring strong {
      max-width: 58px;
    }

    :root[data-density='compact'] .total-card__empty {
      min-height: 32px;
    }
  }
</style>
