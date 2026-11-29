<script lang="ts">
  import Icon from './Icon.svelte';
  import QuotaReset from './QuotaReset.svelte';
  import {
    compactDeadline,
    formatLimit,
    formatReset,
    isUnstartedSession,
    paceTooltip,
    projectPace,
    quotaNow,
  } from './pacing';
  import type { QuotaWindow } from './types';

  interface Props {
    quota: QuotaWindow;
    now: number;
    usageDisplay: 'used' | 'left';
    resetDisplay: 'countdown' | 'exact';
    timeFormat: 'system' | 'twelveHour' | 'twentyFourHour';
    alwaysShowPacing: boolean;
    sessionWindow?: boolean;
    /** One account among several in a card: the quota fits on two short lines. */
    compact?: boolean;
    onToggleUsage: () => void;
    onToggleReset: () => void;
  }

  let {
    quota,
    now,
    usageDisplay,
    resetDisplay,
    timeFormat,
    alwaysShowPacing,
    sessionWindow = false,
    compact = false,
    onToggleUsage,
    onToggleReset,
  }: Props = $props();
  const notStarted = $derived(isUnstartedSession(quota, sessionWindow));
  const used = $derived(Math.min(100, Math.max(0, quota.usedPercent)));
  const usedDisplay = $derived(Math.floor(used));
  const remainingDisplay = $derived(100 - usedDisplay);
  const countUnit = $derived(quota.unit?.trim() || 'requests');
  const estimateNote = $derived(
    quota.sourceNote?.trim() || 'Estimated from local usage data and may differ from billed usage.',
  );
  const reading = $derived.by(() => {
    if (quota.format === 'count' && quota.usedValue !== null && quota.limitValue !== null) {
      const value =
        usageDisplay === 'left'
          ? Math.ceil(Math.max(0, quota.limitValue - quota.usedValue))
          : Math.floor(Math.max(0, quota.usedValue));
      return `${value} ${countUnit} ${usageDisplay}`;
    }
    if (quota.format === 'dollars' && quota.usedValue !== null) {
      if (usageDisplay === 'left' && quota.limitValue !== null) {
        return `$${Math.max(0, quota.limitValue - quota.usedValue).toFixed(2)} left`;
      }
      return `$${quota.usedValue.toFixed(2)} spent`;
    }
    return `${usageDisplay === 'used' ? usedDisplay : remainingDisplay}% ${usageDisplay}`;
  });
  const readingTooltip = $derived.by(() => {
    if (quota.format === 'count' && quota.usedValue !== null && quota.limitValue !== null) {
      const opposite =
        usageDisplay === 'left'
          ? Math.floor(Math.max(0, quota.usedValue))
          : Math.ceil(Math.max(0, quota.limitValue - quota.usedValue));
      return `${opposite} ${countUnit} ${usageDisplay === 'left' ? 'used' : 'left'}`;
    }
    if (quota.format === 'dollars' && quota.usedValue !== null) {
      if (usageDisplay === 'left') return `$${quota.usedValue.toFixed(2)} spent`;
      if (quota.limitValue !== null)
        return `$${Math.max(0, quota.limitValue - quota.usedValue).toFixed(2)} left`;
      return null;
    }
    return usageDisplay === 'left' ? `${usedDisplay}% used` : `${remainingDisplay}% left`;
  });
  const fillPercent = $derived.by(() => {
    if (
      quota.format === 'dollars' &&
      quota.usedValue !== null &&
      quota.limitValue !== null &&
      quota.limitValue > 0
    ) {
      const displayed =
        usageDisplay === 'left' ? Math.max(0, quota.limitValue - quota.usedValue) : quota.usedValue;
      return Math.min(
        100,
        Math.max(0, ((Math.round(displayed * 100) / 100) * 100) / quota.limitValue),
      );
    }
    return usageDisplay === 'used' ? usedDisplay : remainingDisplay;
  });
  const serverNow = $derived(quotaNow(quota, now));
  const pace = $derived(projectPace(quota, now));
  const paceDetail = $derived(paceTooltip(pace));
  const roundedUsed = $derived(usedDisplay);
  const severity = $derived(
    pace.severity === 'level'
      ? roundedUsed >= 90
        ? 'critical'
        : roundedUsed >= 80
          ? 'warning'
          : 'normal'
      : pace.severity === 'healthy'
        ? 'normal'
        : pace.severity === 'close'
          ? 'warning'
          : 'critical',
  );
  const showPace = $derived(
    pace.severity === 'close' ||
      pace.severity === 'runningOut' ||
      pace.severity === 'spent' ||
      (alwaysShowPacing && pace.severity === 'healthy'),
  );
  const paceLabel = $derived.by(() => {
    if (pace.severity === 'spent') return 'Limit reached';
    if (pace.severity === 'runningOut')
      return pace.runOutAt === null
        ? null
        : formatLimit(pace.runOutAt, serverNow, resetDisplay, timeFormat);
    if (pace.projectedUsedPercent === null) return null;
    const left = Math.max(0, 100 - pace.projectedUsedPercent);
    return pace.severity === 'close' ? `~${Math.max(1, Math.round(left))}% spare` : paceDetail;
  });
  const paceTickPercent = $derived(
    pace.evenPacePercent === null
      ? null
      : usageDisplay === 'left'
        ? 100 - pace.evenPacePercent
        : pace.evenPacePercent,
  );
  const pacing = $derived(pace.severity === 'spent' || pace.severity === 'runningOut');
  const compactReset = $derived(
    compactDeadline(formatReset(quota.resetsAt, serverNow, resetDisplay, timeFormat)),
  );
  const resetTooltip = $derived(
    formatReset(
      quota.resetsAt,
      serverNow,
      resetDisplay === 'countdown' ? 'exact' : 'countdown',
      timeFormat,
    ),
  );
  const compactTooltip = $derived(
    [pacing ? (paceLabel ?? 'Limit reached') : null, paceDetail]
      .filter((line, index, lines) => line && lines.indexOf(line) === index)
      .join(' · ') || undefined,
  );
</script>

{#if compact}
  <section
    class="metric quota-line"
    class:quota-line--pacing={pacing}
    aria-label={`${quota.label} quota`}
  >
    <div class="quota-line__top">
      <h2 class="quota-line__label">
        {quota.label}
        {#if quota.estimated}
          <span
            class="metric-estimate"
            data-tooltip={estimateNote}
            aria-label="Estimated quota"
            role="img"><Icon name="about" size={10} strokeWidth={1.9} /></span
          >
        {/if}
      </h2>
      {#if pacing}
        <span
          class="quota-line__pace"
          data-tooltip={compactTooltip}
          role="img"
          aria-label={pace.severity === 'spent'
            ? 'Limit reached'
            : (paceLabel ?? 'Will reach limit')}
          ><Icon name="flame-filled" size={10} strokeWidth={1.8} /></span
        >
      {/if}
      <button
        type="button"
        class="quota-line__reading"
        data-tooltip={readingTooltip ?? undefined}
        onclick={onToggleUsage}>{reading}</button
      >
      {#if notStarted}
        <span class="quota-line__reset">Not started</span>
      {:else}
        <button
          type="button"
          class="quota-line__reset"
          data-tooltip={quota.resetsAt ? resetTooltip : undefined}
          onclick={onToggleReset}>{compactReset}</button
        >
      {/if}
    </div>
    <div class="meter-shell" data-tooltip={compactTooltip}>
      <div
        class="meter meter--{severity}"
        role="progressbar"
        aria-label={`${quota.label} used`}
        aria-valuemin="0"
        aria-valuemax="100"
        aria-valuenow={used}
      >
        <span
          class="meter__fill"
          class:meter__fill--visible={fillPercent > 0}
          style={`--fill-percent: ${fillPercent}%`}
        ></span>
      </div>
      {#if showPace && paceTickPercent !== null}
        <span
          class="meter__pace"
          style={`--pace-percent: ${Math.min(100, Math.max(0, paceTickPercent))}%`}
          aria-hidden="true"
        ></span>
      {/if}
    </div>
  </section>
{:else}
  <section class="metric" aria-label={`${quota.label} quota`}>
    <div class="metric__heading">
      <h2>
        {quota.label}
        {#if quota.estimated}
          <span
            class="metric-estimate"
            data-tooltip={estimateNote}
            aria-label="Estimated quota"
            role="img"><Icon name="about" size={11} strokeWidth={1.9} /></span
          >
        {/if}
      </h2>
      {#if showPace}
        {#if pace.severity === 'spent' || pace.severity === 'runningOut'}
          {#if pace.severity === 'runningOut' && paceLabel}
            <button
              type="button"
              class="pace-warning"
              data-tooltip={paceDetail ?? undefined}
              aria-label={paceLabel}
              onclick={onToggleReset}
              ><span class="pace-warning__icon"
                ><Icon name="flame-filled" size={11} strokeWidth={1.8} /></span
              >{paceLabel}</button
            >
          {:else}
            <span
              class="pace-warning"
              data-tooltip={paceDetail ?? undefined}
              aria-label={pace.severity === 'spent' ? 'Limit reached' : 'Will reach limit'}
              ><span class="pace-warning__icon"
                ><Icon name="flame-filled" size={11} strokeWidth={1.8} /></span
              >{paceLabel ?? ''}</span
            >
          {/if}
        {:else if paceLabel}
          <span data-tooltip={pace.severity === 'close' ? (paceDetail ?? undefined) : undefined}
            >{paceLabel}</span
          >
        {/if}
      {/if}
    </div>

    <div class="meter-shell" data-tooltip={paceDetail ?? undefined}>
      <div
        class="meter meter--{severity}"
        role="progressbar"
        aria-label={`${quota.label} used`}
        aria-valuemin="0"
        aria-valuemax="100"
        aria-valuenow={used}
      >
        <span
          class="meter__fill"
          class:meter__fill--visible={fillPercent > 0}
          style={`--fill-percent: ${fillPercent}%`}
        ></span>
      </div>
      {#if showPace && paceTickPercent !== null}
        <span
          class="meter__pace"
          style={`--pace-percent: ${Math.min(100, Math.max(0, paceTickPercent))}%`}
          aria-hidden="true"
        ></span>
      {/if}
    </div>

    <div class="metric__reading">
      <button type="button" data-tooltip={readingTooltip ?? undefined} onclick={onToggleUsage}>
        {reading}
      </button>
      {#if notStarted}
        <span>Not started</span>
      {:else}
        <QuotaReset
          resetsAt={quota.resetsAt}
          now={serverNow}
          {resetDisplay}
          {timeFormat}
          {onToggleReset}
        />
      {/if}
    </div>
  </section>
{/if}

<style>
  :global {
    .metric__heading .pace-warning {
      display: inline-flex;
      align-items: center;
      gap: 3px;
      margin: 0;
      padding: 0;
      border: 0;
      color: var(--secondary);
      background: transparent;
      font: inherit;
      font-size: 13px;
      line-height: 17px;
    }

    .metric__heading .metric-estimate {
      display: inline-flex;
      margin-left: 3px;
      color: var(--secondary);
      vertical-align: -1px;
    }

    .metric__heading .pace-warning__icon {
      color: var(--meter-critical);
    }

    /* A quota on two short lines: label, reading and reset over a thin meter. */
    .metric.quota-line {
      padding: 4px 14px 5px;
    }

    .quota-line__top {
      display: flex;
      align-items: baseline;
      gap: 6px;
      font-size: 12px;
      line-height: 15px;
    }

    .quota-line__label {
      min-width: 0;
      flex: 1 1 auto;
      margin: 0;
      overflow: hidden;
      color: var(--secondary);
      font-size: 12px;
      font-weight: 500;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    .quota-line__label .metric-estimate {
      display: inline-flex;
      margin-left: 2px;
      vertical-align: -1px;
    }

    .quota-line__pace {
      display: inline-flex;
      align-self: center;
      color: var(--meter-critical);
    }

    .quota-line__reading,
    .quota-line__reset {
      flex: none;
      padding: 0;
      border: 0;
      border-radius: 4px;
      background: none;
      font: inherit;
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }

    .quota-line__reading {
      color: var(--text);
      font-weight: 600;
    }

    .quota-line__reset {
      color: var(--secondary);
    }

    .quota-line__reading + .quota-line__reset::before {
      margin-right: 6px;
      color: var(--tertiary);
      content: '·';
    }

    .quota-line button {
      cursor: pointer;
    }

    .quota-line button:hover,
    .quota-line button:focus-visible {
      background: var(--button-hover);
      box-shadow: 0 0 0 2px var(--button-hover);
    }

    .quota-line--pacing .quota-line__reading {
      color: var(--meter-critical);
    }

    .quota-line .meter-shell {
      margin: 4px 0 0;
    }

    .quota-line .meter {
      height: 4px;
      margin: 0;
    }

    .quota-line .meter__pace {
      top: -2px;
      height: 8px;
    }

    .metric--no-data.quota-line {
      padding-bottom: 4px;
    }

    .metric--no-data.quota-line .quota-line__label,
    .metric--no-data.quota-line .quota-line__reading {
      color: var(--tertiary);
      font-weight: 500;
    }

    .meter__fill {
      position: absolute;
      inset: 0 auto 0 0;
      width: 0;
      border-radius: inherit;
      background: var(--meter-fill);
      transition:
        width var(--motion-switch),
        background-color var(--motion-switch);
    }

    .meter__fill--visible {
      width: max(5px, var(--fill-percent));
    }

    .meter--warning .meter__fill {
      background: var(--meter-warning);
    }

    .meter--critical .meter__fill {
      background: var(--meter-critical);
    }

    .meter__pace {
      position: absolute;
      top: -2px;
      left: clamp(1px, var(--pace-percent), calc(100% - 1px));
      width: 2px;
      height: 9px;
      border-radius: 2px;
      background: var(--secondary);
      transform: translateX(-1px);
    }

    .metric__reading button {
      padding: 0;
      border: 0;
      border-radius: 6px;
      color: inherit;
      background: none;
      cursor: pointer;
      transition:
        color 120ms ease,
        background-color 120ms ease;
    }

    .metric__reading button:first-child {
      color: var(--text);
      font-weight: 500;
    }

    .metric__reading button:hover,
    .metric__reading button:focus-visible {
      background: var(--button-hover);
      box-shadow: 0 0 0 3px var(--button-hover);
    }
  }
</style>
