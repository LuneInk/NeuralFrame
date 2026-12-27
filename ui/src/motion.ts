import { onWindowVisibility, windowHidden } from "./windowVisibility";
import type { MotionPreference, MotionQuality } from "./motionPreferences";
import { motionFrames } from "./motionFrames";
import { glassBudget } from "./motionTiming";
import { effectiveMotionQuality, performanceTier, type MotionEnvironment } from "./performanceTier";
import { inspectRenderer, rendererDetected } from "./liquid-glass/lensProgram";
import { observeGlassEngine } from "./components/liquid-glass/engine";
import { clearMotionResiduals, installButtonLights, scaleMotionDuration, syncGlassMotion } from "./glassMotion";

const reducedQueries = [
  matchMedia("(prefers-reduced-motion: reduce)"),
  matchMedia("(prefers-reduced-transparency: reduce)"),
  matchMedia("(forced-colors: active)"),
];
// Cache accessibility media state from `change` events instead of polling `.matches` on
// frames/pointermove; reading `.matches` in Chromium before MediaFeaturesChanged runs
// updates Blink's cached flag silently and suppresses the `change` event.
const reducedState = reducedQueries.map(query => query.matches);
const systemReduced = () => reducedState.some(Boolean);
const listeners = new Set<() => void>();
let preference: MotionPreference = "auto";
let environment: MotionEnvironment = {};
let renderer: string | null | undefined;
let activeGlassContext: WebGL2RenderingContext | null = null;
let status = { ...performanceTier({ preference }), gameRunning: false };
let effectiveQuality: MotionQuality = status.quality;

export const getMotionStatus = () => status;
export const getEffectiveMotionQuality = (): MotionQuality => effectiveQuality;
export function subscribeMotion(notify: () => void) {
  listeners.add(notify);
  return () => { listeners.delete(notify); };
}

function computeEffectiveQuality(): MotionQuality {
  const root = document.documentElement;
  const paused = root.dataset.safeGraphics === "true" || systemReduced() || motionPaused();
  return effectiveMotionQuality(status.quality, paused);
}

function syncRuntimeMotion(forceNotify = false) {
  const nextEffective = computeEffectiveQuality();
  const effectiveChanged = nextEffective !== effectiveQuality;
  effectiveQuality = nextEffective;
  // Focus and game state can change together. A second notification must
  // not re-draw idle glass or scan every card for old pointer coordinates.
  const wake = effectiveChanged && !!activeGlassContext && !activeGlassContext.isContextLost();
  syncGlassMotion(nextEffective, { wake });
  if (effectiveChanged && nextEffective === "reduced") stopMotion();
  if (effectiveChanged || forceNotify) {
    for (const notify of listeners) notify();
  }
}

function refreshQuality() {
  const root = document.documentElement;
  const tier = performanceTier({
    logicalCores: navigator.hardwareConcurrency,
    ...environment,
    renderer, preference,
    safeGraphics: root.dataset.safeGraphics === "true",
    accessibility: systemReduced(),
    constrained: glassBudget.constrained,
  });
  const nextStatus = { ...tier, gameRunning: root.hasAttribute("data-game-running") };
  const statusChanged =
    status.quality !== nextStatus.quality ||
    status.base !== nextStatus.base ||
    status.limited !== nextStatus.limited ||
    status.reason !== nextStatus.reason ||
    status.label !== nextStatus.label ||
    status.gameRunning !== nextStatus.gameRunning;
  if (statusChanged) status = nextStatus;
  if (root.dataset.motion !== status.quality) root.dataset.motion = status.quality;
  if (status.limited) root.dataset.glassBudget = "constrained";
  else delete root.dataset.glassBudget;
  syncRuntimeMotion(statusChanged);
}

export function applyMotionQuality(value: MotionPreference) {
  preference = value;
  document.documentElement.dataset.motionPreference = value;
  refreshQuality();
}

export function updateMotionEnvironment(update: MotionEnvironment = {}) {
  environment = { ...environment, ...update };
  refreshQuality();
}

export function motionPaused() {
  const { gameRunning, background } = document.documentElement.dataset;
  return gameRunning !== undefined || background !== undefined || windowHidden();
}

export function motionEnabled() {
  const { motion, safeGraphics } = document.documentElement.dataset;
  return motion !== "reduced" && safeGraphics !== "true" && !systemReduced() && !motionPaused();
}

export function fullMotion() {
  return document.documentElement.dataset.motion === "full";
}

// These effects are finite with no forwards fill. Finish them on interruption
// so CSS immediately takes over. Chromium 130 can retain the animation and
// its detached target indefinitely after cancel(), including an entire editor.
const animations = new Set<Animation>();
function stopMotion() {
  themeTransition?.skipTransition();
  for (const animation of animations) animation.finish();
  animations.clear();
  clearMotionResiduals();
}

export function animateMotion(element: Element, keyframes: Keyframe[], options: KeyframeAnimationOptions) {
  if (!motionEnabled() || !element.isConnected) return;
  const scaledOptions = typeof options.duration === "number"
    ? { ...options, duration: scaleMotionDuration(options.duration, effectiveQuality) }
    : options;
  if (typeof scaledOptions.duration === "number" && scaledOptions.duration <= 0) return;
  const animation = element.animate(keyframes, { easing: "cubic-bezier(.2,.76,.28,1)", ...scaledOptions });
  animations.add(animation);
  const forget = () => animations.delete(animation);
  void animation.finished.then(forget, forget);
  return animation;
}

// A single cross-fade avoids transitioning thousands of rows and nested glass surfaces.
let themeTransition: ViewTransition | undefined;
export function transitionTheme(apply: () => void) {
  themeTransition?.skipTransition();
  if (!motionEnabled() || !document.startViewTransition) {
    apply();
    return;
  }
  const transition = document.startViewTransition(apply);
  themeTransition = transition;
  // Chromium rejects ready when a second theme change interrupts the first.
  void transition.ready.catch(() => {});
  void transition.finished.finally(() => {
    if (themeTransition === transition) themeTransition = undefined;
  });
}

// Limit decorative work when another window has focus, including an active game.
// Reuse renderer lifecycle events instead of polling the process list.
export function installBackgroundMotion() {
  const root = document.documentElement;
  const RECOVERY_BURST_FRAMES = 8;
  let sample = 0;
  let recoveryRemaining = 0;
  const stopIfNeeded = () => {
    syncRuntimeMotion();
    if (motionPaused() || !status.limited) {
      motionFrames.cancel(sample);
      sample = 0;
      recoveryRemaining = 0;
      if (motionPaused()) glassBudget.pause();
    }
  };
  const detected = (event: Event) => {
    const value = (event as CustomEvent<string | null>).detail;
    if (renderer === value) return;
    renderer = value;
    refreshQuality();
  };
  const canSampleBudget = () =>
    !motionPaused() &&
    root.dataset.safeGraphics !== "true" &&
    !systemReduced() &&
    (root.dataset.motion !== "reduced" || status.limited);
  // The lower tier may be CSS-only, so no lens frames are available to
  // measure recovery. On real user interaction, sample a short bounded burst
  // of display frames (stopping once the burst finishes — never idle polling)
  // so discrete clicks and page switches can verify smooth cadence and recover.
  const runRecoveryFrame = (now: number) => {
    sample = 0;
    if (!status.limited || !canSampleBudget()) {
      recoveryRemaining = 0;
      return;
    }
    glassBudget.sample(now);
    if (status.limited && canSampleBudget() && --recoveryRemaining > 0) {
      sample = motionFrames.input(runRecoveryFrame);
    } else {
      recoveryRemaining = 0;
    }
  };
  const checkRecovery = () => {
    if (!status.limited || !glassBudget.canRecover(performance.now()) || !canSampleBudget()) return;
    recoveryRemaining = RECOVERY_BURST_FRAMES;
    if (!sample) sample = motionFrames.input(runRecoveryFrame);
  };
  const breakStreak = () => {
    glassBudget.breakStreak();
  };
  const offBudget = glassBudget.subscribe(refreshQuality);
  const buttonLights = installButtonLights();
  // A native file picker can swallow both the release and Chromium's blur.
  // The effective tier also covers Electron focus, visibility and reduced motion.
  const offLights = subscribeMotion(() => {
    if (effectiveQuality === "reduced") buttonLights.reset();
  });
  document.addEventListener(rendererDetected, detected);
  const offEngine = observeGlassEngine({
    renderer: gl => {
      activeGlassContext = gl;
      inspectRenderer(gl);
      syncGlassMotion(effectiveQuality, { wake: Boolean(gl && !gl.isContextLost()) });
    },
    frame: now => {
      if (canSampleBudget()) glassBudget.sample(now);
    },
  });
  document.addEventListener("pointermove", checkRecovery, { passive: true });
  document.addEventListener("pointerdown", checkRecovery, { passive: true });
  document.addEventListener("keydown", checkRecovery);
  document.addEventListener("scroll", checkRecovery, { capture: true, passive: true });
  window.addEventListener("resize", breakStreak, { passive: true });
  // A running-game sample can expire while a different page is visible.
  // Only change the global pause selector when we are actually in the background.
  const pause = () => {
    const state = root.hasAttribute("data-game-running") ? "game" : "";
    if (root.dataset.background !== state) root.dataset.background = state;
    stopIfNeeded();
  };
  const resume = () => {
    root.removeAttribute("data-background");
    stopIfNeeded();
  };
  // Scroll takes priority over tilting covers or revealing the next row of artwork.
  // A single trailing timer also covers wheels that produce no scrollend event.
  let scrolling: HTMLElement | undefined;
  let release: number | undefined;
  const endScroll = () => {
    clearTimeout(release);
    scrolling?.removeAttribute("data-scrolling");
    scrolling = undefined;
  };
  const scroll = (event: Event) => {
    const target = event.target;
    if (!(target instanceof HTMLElement) || !target.matches(".page-scroll, .home-panel-scroll, .game-list-scroll, .detail-scroll, .component-drawer-body, .settings-panel")) return;
    if (scrolling !== target) {
      endScroll();
      scrolling = target;
      target.setAttribute("data-scrolling", "");
    }
    clearTimeout(release);
    release = window.setTimeout(endScroll, 115);
  };
  document.addEventListener("scroll", scroll, { capture: true, passive: true });
  const observer = new MutationObserver(() => {
    refreshQuality();
    if (root.hasAttribute("data-background")) pause();
    else stopIfNeeded();
  });
  observer.observe(root, { attributes: true, attributeFilter: ["data-safe-graphics", "data-game-running"] });
  const transitionObserver = new MutationObserver(breakStreak);
  transitionObserver.observe(root, { attributes: true, attributeFilter: ["data-theme", "data-backdrop"] });
  const appContent = document.querySelector(".app-content");
  if (appContent) {
    transitionObserver.observe(appContent, { attributes: true, attributeFilter: ["data-page"] });
  }
  const unsubscribe = onWindowVisibility(stopIfNeeded);
  const reducedHandlers = reducedQueries.map((query, index) => {
    const onChange = (event: MediaQueryListEvent) => {
      reducedState[index] = event.matches;
      refreshQuality();
    };
    query.addEventListener("change", onChange);
    return { query, onChange };
  });
  let accessibilitySynced = false;
  reducedQueries.forEach((query, index) => {
    if (reducedState[index] !== query.matches) {
      reducedState[index] = query.matches;
      accessibilitySynced = true;
    }
  });
  if (accessibilitySynced) refreshQuality();
  if (!document.hasFocus()) pause();
  else syncRuntimeMotion();
  // Chromium can miss a blur during native dialogs or window activation.
  const offFocus = window.lab?.onWindowFocus?.(focused => { if (focused) resume(); else pause(); });
  window.addEventListener("blur", pause);
  window.addEventListener("focus", resume);
  return () => {
    document.removeEventListener("scroll", scroll, true);
    endScroll();
    observer.disconnect();
    transitionObserver.disconnect();
    unsubscribe();
    for (const { query, onChange } of reducedHandlers) query.removeEventListener("change", onChange);
    offEngine();
    offLights();
    buttonLights.dispose();
    activeGlassContext = null;
    offBudget();
    document.removeEventListener(rendererDetected, detected);
    document.removeEventListener("pointermove", checkRecovery);
    document.removeEventListener("pointerdown", checkRecovery);
    document.removeEventListener("keydown", checkRecovery);
    document.removeEventListener("scroll", checkRecovery, true);
    window.removeEventListener("resize", breakStreak);
    motionFrames.cancel(sample);
    recoveryRemaining = 0;
    stopMotion();
    offFocus?.();
    window.removeEventListener("blur", pause);
    window.removeEventListener("focus", resume);
    root.removeAttribute("data-background");
  };
}
