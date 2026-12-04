import { currentMonitor, getCurrentWindow } from '@tauri-apps/api/window';
import { fitPanelToContent } from './backend';
import { springMotion } from './motion';
import { panelTargetHeight, screenPanelHeight, shouldDeferPanelFit } from './panelSizing';

export type AppScreen =
  'dashboard' | 'customize' | 'settings' | `provider:${string}` | `cliproxyapi:${number}`;

interface WindowControllerOptions {
  screen: () => AppScreen;
  refreshing: () => boolean;
  reordering: () => boolean;
  automatic: () => boolean;
  reducedMotion: () => boolean;
  onError: (message: string) => void;
}

function cssPixels(value: string) {
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) ? parsed : 0;
}

export function createWindowController(options: WindowControllerOptions) {
  let measureFrame = 0;
  // The reduced-motion morph fit has its own frame so a plain scheduleFit cannot cancel the fit
  // that ends the morph.
  let morphFrame = 0;
  let resizeFrame = 0;
  let resizeGeneration = 0;
  let resizeAvailable = true;
  // Bootstrap may measure cached content before the first native show event.
  let visible: boolean | undefined;
  let initialFit = true;
  let contentMorphActive = false;
  let contentMorphTimer: ReturnType<typeof setTimeout> | undefined;
  let resizeInFlight = false;
  let pendingResizeHeight: number | null = null;
  let dashboardBodyHeight: number | null = null;
  let lastWorkAreaHeight: number | null = null;

  function shouldDefer() {
    return (
      options.reordering() ||
      (!initialFit &&
        !contentMorphActive &&
        shouldDeferPanelFit(options.screen(), options.refreshing()))
    );
  }

  function cancelPendingResize() {
    if (typeof window === 'undefined') return;
    window.cancelAnimationFrame(resizeFrame);
    pendingResizeHeight = null;
    resizeGeneration += 1;
  }

  function beginContentMorph() {
    if (typeof window === 'undefined' || visible === false) return;
    cancelPendingResize();
    window.clearTimeout(contentMorphTimer);
    window.cancelAnimationFrame(morphFrame);
    if (!options.automatic()) {
      contentMorphActive = false;
      scheduleFit();
      return;
    }
    contentMorphActive = true;
    if (options.reducedMotion()) {
      window.cancelAnimationFrame(measureFrame);
      morphFrame = window.requestAnimationFrame(() => {
        void fit().finally(() => {
          contentMorphActive = false;
        });
      });
      return;
    }
    const duration = springMotion(false).duration;
    contentMorphTimer = window.setTimeout(() => {
      // Run one final direct fit after the CSS/JS transition finishes so the window
      // always settles at the full post-morph height even if a background refresh is active.
      void fit().finally(() => {
        contentMorphActive = false;
        scheduleFit();
      });
    }, duration + 60);
  }

  function scheduleFit() {
    if (typeof window === 'undefined' || visible === false) return;
    if (shouldDefer()) {
      window.cancelAnimationFrame(measureFrame);
      cancelPendingResize();
      return;
    }
    window.cancelAnimationFrame(measureFrame);
    measureFrame = window.requestAnimationFrame(() => void fit());
  }

  async function fit() {
    if (visible === false || shouldDefer()) return;
    const generation = ++resizeGeneration;
    const screen = options.screen();
    const page = document.querySelector<HTMLElement>(
      `.screen-page[data-screen="${screen}"]:not([inert])`,
    );
    const content = document.querySelector<HTMLElement>('.content');
    const header = document.querySelector<HTMLElement>('.screen-header');
    const dragger = document.querySelector<HTMLElement>('.panel-resize-dragger');
    const floatingChrome = document.querySelector<HTMLElement>('.floating-chrome');
    if (!page || !content) return;

    if (!options.automatic() || !('__TAURI_INTERNALS__' in window) || !resizeAvailable) {
      initialFit = false;
      return;
    }

    const renderedHeight = page.getBoundingClientRect().height;
    const pageHeight = renderedHeight > 0 ? renderedHeight : page.offsetHeight || page.scrollHeight;
    const contentStyle = window.getComputedStyle(content);
    const contentPadding =
      cssPixels(contentStyle.paddingTop) + cssPixels(contentStyle.paddingBottom);
    const chromeHeight = floatingChrome?.offsetHeight ?? 0;
    const idealHeight =
      pageHeight +
      contentPadding +
      (header?.offsetHeight ?? 0) +
      (dragger?.offsetHeight ?? 0) +
      chromeHeight;
    let workAreaHeight: number;
    if (contentMorphActive && lastWorkAreaHeight !== null) {
      workAreaHeight = lastWorkAreaHeight;
    } else {
      const monitor = await currentMonitor().catch(() => null);
      if (generation !== resizeGeneration) return;
      workAreaHeight = monitor
        ? monitor.workArea.size.height / monitor.scaleFactor
        : window.screen.availHeight;
      lastWorkAreaHeight = workAreaHeight;
    }
    const contentTarget = panelTargetHeight(idealHeight, workAreaHeight);
    if (screen === 'dashboard') dashboardBodyHeight = contentTarget - chromeHeight;

    let current: number | null = null;
    if (screen === 'settings' && dashboardBodyHeight === null) {
      const appWindow = getCurrentWindow();
      const scale = await appWindow.scaleFactor();
      current = (await appWindow.innerSize()).height / scale;
      if (generation !== resizeGeneration) return;
    }
    const dashboardTarget = panelTargetHeight(
      (dashboardBodyHeight ?? Math.round(current ?? contentTarget) - chromeHeight) + chromeHeight,
      workAreaHeight,
    );
    const target = screenPanelHeight(screen, contentTarget, dashboardTarget);

    if (initialFit || options.reducedMotion() || contentMorphActive) {
      window.cancelAnimationFrame(resizeFrame);
      await resize(target);
      return;
    }

    if (current === null) {
      const appWindow = getCurrentWindow();
      const scale = await appWindow.scaleFactor();
      current = (await appWindow.innerSize()).height / scale;
    }
    if (generation !== resizeGeneration) return;
    window.cancelAnimationFrame(resizeFrame);
    if (Math.abs(current - target) < 1) return;

    const started = performance.now();
    const motion = springMotion(false);
    const animate = (time: number) => {
      if (generation !== resizeGeneration || !options.automatic()) return;
      const progress = Math.min(1, (time - started) / motion.duration);
      const eased = motion.easing(progress);
      void resize(Math.round(current + (target - current) * eased));
      if (progress < 1) resizeFrame = window.requestAnimationFrame(animate);
    };
    resizeFrame = window.requestAnimationFrame(animate);
  }

  async function resize(height: number) {
    pendingResizeHeight = height;
    if (resizeInFlight) return;
    resizeInFlight = true;
    try {
      while (pendingResizeHeight !== null && resizeAvailable && options.automatic()) {
        const nextHeight = pendingResizeHeight;
        pendingResizeHeight = null;
        initialFit = false;
        const generation = resizeGeneration;
        try {
          await fitPanelToContent(nextHeight);
        } catch {
          if (generation !== resizeGeneration) continue;
          pendingResizeHeight = null;
          resizeAvailable = false;
          options.onError('OpenQuota window could not adapt to its content.');
        }
      }
    } finally {
      resizeInFlight = false;
    }
  }

  function setVisible(next: boolean) {
    if (visible === next) return;
    visible = next;
    window.clearTimeout(contentMorphTimer);
    contentMorphActive = false;
    window.cancelAnimationFrame(measureFrame);
    window.cancelAnimationFrame(morphFrame);
    cancelPendingResize();
    if (visible) {
      initialFit = true;
      resizeAvailable = true;
      scheduleFit();
    }
  }

  return { beginContentMorph, scheduleFit, setVisible, dispose: () => setVisible(false) };
}
