import { setGlassCursorMode } from "./components/liquid-glass/cursor.ts";
import type { MotionQuality } from "./motionPreferences.ts";
import {
  COHESION,
  GLOW,
  GLOW_BRIEF,
  GLOW_SMALL,
  GOOEY,
  LIGHT,
  MENU,
  MIRROR,
  MORPH,
  MORPH_GLOW,
  MORPH_GLOW_SMALL,
  PULL,
  QUICK,
  SPRINGS,
  getGlassEngine,
  glassTempo,
  setGlassTempo,
  type GlassTempo,
} from "./components/liquid-glass/engine.ts";
import { PRESS } from "./components/liquid-glass/controls/glass/physics.ts";
import type { GlassOptics } from "./components/liquid-glass/glass-layer.tsx";

type MutableSpring = { omega: number; zeta: number };
type MutableSprings = Record<keyof typeof SPRINGS, MutableSpring>;

export interface GlassMotionProfile {
  readonly tier: MotionQuality;
  readonly durationScale: number;
  readonly tempo: GlassTempo;
  readonly lensDisabled: boolean;
  readonly button: {
    readonly pull: boolean;
  };
  readonly navTrack: GlassOptics;
  readonly switchProps: {
    readonly lensScale: number;
    readonly refraction: number;
    readonly knobBounce: number;
  };
  readonly sliderProps: {
    readonly lensScale: number;
    readonly refraction: number;
    readonly motionStretch: number;
    readonly motionSmoothing: number;
    readonly pressSpeed: number;
    readonly pressBounce: number;
  };
  readonly checkboxProps: {
    readonly swell: number;
  };
}

const PROFILES: Record<MotionQuality, GlassMotionProfile> = {
  full: {
    tier: "full",
    durationScale: 1,
    tempo: "quick",
    lensDisabled: false,
    button: {
      pull: true,
    },
    navTrack: {
      pointerLight: false,
      refraction: 1,
      caustic: 1,
      cursorLight: true,
      mirror: 1,
    },
    switchProps: {
      lensScale: 1.55,
      refraction: 26,
      knobBounce: 0.3,
    },
    sliderProps: {
      lensScale: 1,
      refraction: 37,
      motionStretch: 3,
      motionSmoothing: 30,
      pressSpeed: 16,
      pressBounce: 0.4,
    },
    checkboxProps: {
      swell: 1.18,
    },
  },
  balanced: {
    tier: "balanced",
    durationScale: 0.62,
    tempo: "quick",
    lensDisabled: false,
    button: {
      pull: true,
    },
    navTrack: {
      pointerLight: false,
      refraction: 0.85,
      bendDepth: 0.85,
      caustic: 0.55,
      shadow: 1,
      cursorLight: false,
      mirror: 0.4,
    },
    switchProps: {
      lensScale: 1.25,
      refraction: 16,
      knobBounce: 0.08,
    },
    sliderProps: {
      lensScale: 0.75,
      refraction: 20,
      motionStretch: 1.1,
      motionSmoothing: 52,
      pressSpeed: 26,
      pressBounce: 0.1,
    },
    checkboxProps: {
      swell: 1.08,
    },
  },
  reduced: {
    tier: "reduced",
    durationScale: 0,
    tempo: "quick",
    lensDisabled: true,
    button: {
      pull: false,
    },
    navTrack: {
      pointerLight: false,
      refraction: 0.65,
      bendDepth: 0.6,
      rim: 0.9,
      reflection: 0.85,
      fresnel: 0.7,
      caustic: 0,
      shadow: 0.85,
      cursorLight: false,
      mirror: 0,
    },
    switchProps: {
      lensScale: 1,
      refraction: 8,
      knobBounce: 0,
    },
    sliderProps: {
      lensScale: 0.57,
      refraction: 10,
      motionStretch: 0,
      motionSmoothing: 6000,
      pressSpeed: 6000,
      pressBounce: 0,
    },
    checkboxProps: {
      swell: 1,
    },
  },
};

export function getGlassMotionProfile(tier: MotionQuality): GlassMotionProfile {
  return PROFILES[tier];
}

export function scaleMotionDuration(duration: number, tier: MotionQuality): number {
  if (!Number.isFinite(duration) || duration <= 0) return 0;
  if (tier === "reduced") return 0;
  if (tier === "full") return duration;
  return Math.min(duration, Math.max(50, Math.round(duration * PROFILES.balanced.durationScale)));
}

interface EngineDefaults {
  springs: MutableSprings;
  press: MutableSpring;
  pull: typeof PULL;
  cohesion: typeof COHESION;
  light: typeof LIGHT;
  glow: typeof GLOW;
  glowSmall: typeof GLOW_SMALL;
  glowBrief: typeof GLOW_BRIEF;
  morphGlow: typeof MORPH_GLOW;
  morphGlowSmall: typeof MORPH_GLOW_SMALL;
  mirror: typeof MIRROR;
  gooey: typeof GOOEY;
  morph: typeof MORPH;
  menu: typeof MENU;
  quick: {
    stretch: { open: number; close: number };
    morph: { open: number; close: number };
    menu: { open: number; close: number };
  };
}

let defaults: EngineDefaults | null = null;
let appliedTier: MotionQuality | null = null;

function captureDefaults(): EngineDefaults {
  if (defaults) return defaults;
  const springs = {} as MutableSprings;
  for (const key of Object.keys(SPRINGS) as (keyof typeof SPRINGS)[]) {
    springs[key] = { omega: SPRINGS[key].omega, zeta: SPRINGS[key].zeta };
  }
  defaults = {
    springs,
    press: { omega: PRESS.omega, zeta: PRESS.zeta },
    pull: { ...PULL },
    cohesion: { ...COHESION },
    light: { ...LIGHT },
    glow: { ...GLOW },
    glowSmall: { ...GLOW_SMALL },
    glowBrief: { ...GLOW_BRIEF },
    morphGlow: { ...MORPH_GLOW },
    morphGlowSmall: { ...MORPH_GLOW_SMALL },
    mirror: { ...MIRROR },
    gooey: { ...GOOEY },
    morph: { ...MORPH },
    menu: { ...MENU },
    quick: {
      stretch: { ...QUICK.stretch },
      morph: { ...QUICK.morph },
      menu: { ...QUICK.menu },
    },
  };
  return defaults;
}

const SNAP_SPRING: MutableSpring = { omega: 6000, zeta: 1 };

const BALANCED_SPRINGS: MutableSprings = {
  press: { omega: 24, zeta: 0.86 },
  hoverX: { omega: 25, zeta: 0.84 },
  hoverY: { omega: 22, zeta: 0.84 },
  dropletOut: { omega: 8.5, zeta: 0.9 },
  dropletIn: { omega: 20, zeta: 0.92 },
  budBody: { omega: 14, zeta: 0.88 },
  budOut: { omega: 16, zeta: 0.92 },
  budIn: { omega: 44, zeta: 1 },
  slide: { omega: 24, zeta: 0.94 },
  drag: { omega: 56, zeta: 1 },
};

function writeSprings(next: MutableSprings | MutableSpring) {
  const target = SPRINGS as unknown as MutableSprings;
  const uniform = "omega" in next ? next : null;
  for (const key of Object.keys(target) as (keyof typeof SPRINGS)[]) {
    const src = uniform ?? (next as MutableSprings)[key];
    target[key].omega = src.omega;
    target[key].zeta = src.zeta;
  }
}

export function getAppliedGlassMotionTier(): MotionQuality | null {
  return appliedTier;
}

/**
 * Synchronize live upstream Liquid Glass physics constants with the active effective tier
 * and the cursor policy shared by both renderers.
 * Pass `wake: true` only when the shared WebGL2 engine is already initialized and alive.
 */
export function syncGlassMotion(tier: MotionQuality, options: { wake?: boolean } = {}) {
  const base = captureDefaults();
  const profile = PROFILES[tier];

  if (appliedTier !== tier) {
    // Always restore pristine defaults first so omitted fields never carry stale values across tiers.
    writeSprings(base.springs);
    Object.assign(PRESS, base.press);
    Object.assign(PULL, base.pull);
    Object.assign(COHESION, base.cohesion);
    Object.assign(LIGHT, base.light);
    Object.assign(GLOW, base.glow);
    Object.assign(GLOW_SMALL, base.glowSmall);
    Object.assign(GLOW_BRIEF, base.glowBrief);
    Object.assign(MORPH_GLOW, base.morphGlow);
    Object.assign(MORPH_GLOW_SMALL, base.morphGlowSmall);
    Object.assign(MIRROR, base.mirror);
    Object.assign(GOOEY, base.gooey);
    Object.assign(MORPH, base.morph);
    Object.assign(MENU, base.menu);
    Object.assign(QUICK.stretch, base.quick.stretch);
    Object.assign(QUICK.morph, base.quick.morph);
    Object.assign(QUICK.menu, base.quick.menu);

    if (tier === "balanced") {
      writeSprings(BALANCED_SPRINGS);
      PRESS.omega = 24;
      PRESS.zeta = 0.86;
      Object.assign(PULL, {
        on: true,
        smallReach: 2,
        smallReachPerPx: 0.08,
        reach: 1.5,
        reachPerPx: 0.02,
        reachMax: 5,
        follow: 0.12,
        release: 0.24,
        releaseBounce: 0.12,
        stretch: 0.28,
        smallStretchMax: 0.1,
        stretchMax: 0.06,
      });
      COHESION.on = false;
      Object.assign(LIGHT, {
        on: true,
        strength: 0.2,
        strengthDark: 0.11,
        rise: 0.14,
        riseBounce: 0,
        fade: 0.22,
      });
      const balancedGlow = {
        amount: 2.1,
        stack: 2,
        select: 0.28,
        hold: 0.09,
        fadeSpeed: 9.5,
        spreadSpeed: 8,
        coverFadeSpeed: 16,
        halo: 0.15,
      };
      Object.assign(GLOW, balancedGlow, { riseSpeed: 80 });
      Object.assign(GLOW_SMALL, balancedGlow, { riseSpeed: 36 });
      Object.assign(GLOW_BRIEF, { hold: 0.02, riseSpeed: 120, fadeSpeed: 18, spreadSpeed: 16 });
      Object.assign(MORPH_GLOW, balancedGlow, { stack: 2.2, hold: 0.22, riseSpeed: 80 });
      Object.assign(MORPH_GLOW_SMALL, balancedGlow, { stack: 2.2, hold: 0.22, riseSpeed: 36 });
      // Shorter fades still perform a synchronous comparison on every capture.
      MIRROR.fade = 0;
      Object.assign(GOOEY, {
        openSpeed: 17,
        openDamping: 1,
        closeSpeed: 36,
        snapSpeed: 9,
        neckSoftness: 28,
        neckPull: 5,
        kick: 2,
        recoilSpeed: 7,
        recoilDamping: 1,
        triggerSag: 2,
        itemsGap: 0.025,
        itemsFade: 0.12,
      });
      Object.assign(MORPH, {
        openSpeed: 42,
        openDamping: 1,
        crossSpeed: 28,
        crossDamping: 0.88,
        calmSpeed: 20,
        kick: 3,
        drop: 24,
        openDelay: 0.04,
        dropDelay: 0.08,
        dropSpeed: 16,
        closeSpeed: 22,
        closeFade: 0.08,
        contentBlur: 2.5,
      });
      Object.assign(MENU, {
        open: 0.56,
        openBounce: 0.06,
        close: 0.34,
        closeBounce: 0.04,
        reach: 0.28,
        reachBounce: 0.18,
        size: 0.22,
        reachAcross: 0.34,
        reachAcrossBounce: 0.1,
        sizeAcross: 0.36,
        sizeAcrossBounce: 0.06,
        contentBlur: 3,
        contentZoom: 0.08,
        closeFade: 0.08,
      });
      Object.assign(QUICK.stretch, { open: 2.6, close: 1.45 });
      Object.assign(QUICK.morph, { open: 4.4, close: 2.8 });
      Object.assign(QUICK.menu, { open: 0.26, close: 0.18 });
    } else if (tier === "reduced") {
      writeSprings(SNAP_SPRING);
      PRESS.omega = SNAP_SPRING.omega;
      PRESS.zeta = SNAP_SPRING.zeta;
      Object.assign(PULL, {
        on: false,
        follow: 0.01,
        release: 0.01,
        releaseBounce: 0,
        stretch: 0,
        smallStretchMax: 0,
        stretchMax: 0,
      });
      COHESION.on = false;
      Object.assign(LIGHT, {
        on: false,
        strength: 0,
        strengthDark: 0,
        rise: 0.01,
        riseBounce: 0,
        fade: 0.01,
      });
      const zeroGlow = {
        amount: 0,
        select: 0,
        hold: 0,
        riseSpeed: 6000,
        fadeSpeed: 6000,
        spreadSpeed: 6000,
        coverFadeSpeed: 6000,
        halo: 0,
      };
      Object.assign(GLOW, zeroGlow);
      Object.assign(GLOW_SMALL, zeroGlow);
      Object.assign(MORPH_GLOW, zeroGlow);
      Object.assign(MORPH_GLOW_SMALL, zeroGlow);
      Object.assign(GLOW_BRIEF, { hold: 0, riseSpeed: 6000, fadeSpeed: 6000, spreadSpeed: 6000 });
      MIRROR.fade = 0;
      Object.assign(GOOEY, {
        openSpeed: 6000,
        openDamping: 1,
        closeSpeed: 6000,
        snapSpeed: 6000,
        neckSoftness: 0,
        neckPull: 0,
        kick: 0,
        recoilSpeed: 6000,
        recoilDamping: 1,
        triggerSag: 0,
        itemsAt: 0,
        itemsGap: 0,
        itemsFade: 0.01,
      });
      Object.assign(MORPH, {
        openSpeed: 6000,
        openDamping: 1,
        crossSpeed: 6000,
        crossDamping: 1,
        calmSpeed: 6000,
        closePace: 6000,
        kick: 0,
        drop: 0,
        openDelay: 0,
        dropDelay: 0,
        dropSpeed: 6000,
        closeDelay: 0,
        closeSpeed: 6000,
        closeFade: 0,
        closeKick: 0,
        contentBlur: 0,
        zoom: 0,
      });
      Object.assign(MENU, {
        open: 0.05,
        openBounce: 0,
        close: 0.05,
        closeBounce: 0,
        reach: 0.05,
        reachBounce: 0,
        size: 0.05,
        sizeBounce: 0,
        reachAcross: 0.05,
        reachAcrossBounce: 0,
        sizeAcross: 0.05,
        sizeAcrossBounce: 0,
        labelBlur: 0,
        contentBlur: 0,
        contentZoom: 0,
        closeFade: 0,
      });
      Object.assign(QUICK.stretch, { open: 100, close: 100 });
      Object.assign(QUICK.morph, { open: 100, close: 100 });
      Object.assign(QUICK.menu, { open: 0.05, close: 0.05 });
    }
    appliedTier = tier;
    setGlassCursorMode(tier === "full" ? "full" : tier === "balanced" ? "near" : "off");
  }

  if (glassTempo() !== profile.tempo) setGlassTempo(profile.tempo);
  if (options.wake && typeof window !== "undefined") getGlassEngine()?.wake();
}

const RESIDUAL_PROPS = ["--gx", "--gy", "--tilt-x", "--tilt-y"] as const;
const RESIDUAL_SELECTOR = RESIDUAL_PROPS.map(prop => `[style*="${prop}"]`).join(", ");

/** Remove frozen specular/tilt inline custom properties left over when reducing or pausing motion. */
export function clearMotionResiduals(root?: ParentNode) {
  const scope = root ?? (typeof document !== "undefined" ? document : undefined);
  if (!scope) return;
  for (const el of scope.querySelectorAll<HTMLElement>(RESIDUAL_SELECTOR)) {
    for (const prop of RESIDUAL_PROPS) el.style.removeProperty(prop);
  }
}

/** Chromium doesn't keep :active for Enter or a held touch. Follow the
 * same presses as the SDK, including cancellation outside the button. */
export function installButtonLights() {
  const listeners = new AbortController();
  const options = { capture: true, passive: true, signal: listeners.signal };
  const held = new Map<number | "key", HTMLElement>();
  const release = (id: number | "key") => {
    const button = held.get(id);
    if (!button) return;
    held.delete(id);
    if (![...held.values()].includes(button)) button.removeAttribute("data-press-light");
  };
  const press = (target: EventTarget | null, id: number | "key") => {
    if (!(target instanceof Element) || appliedTier === "reduced") return;
    const button = target.closest<HTMLElement>('button[data-glass-variant][data-glass-ready]');
    if (!button || button.matches(disabledOption)) return;
    release(id);
    held.set(id, button);
    button.setAttribute("data-press-light", "");
  };
  const reset = () => {
    for (const button of held.values()) button.removeAttribute("data-press-light");
    held.clear();
  };
  window.addEventListener("pointerdown", e => { if (e.button === 0) press(e.target, e.pointerId); }, options);
  window.addEventListener("pointerup", e => release(e.pointerId), options);
  window.addEventListener("pointercancel", e => release(e.pointerId), options);
  window.addEventListener("keydown", e => {
    if (!e.repeat && (e.key === "Enter" || e.key === " ")) press(e.target, "key");
  }, options);
  window.addEventListener("keyup", e => {
    if (e.key === "Enter" || e.key === " ") release("key");
  }, options);
  window.addEventListener("focusout", () => release("key"), options);
  return {
    reset,
    dispose() {
      listeners.abort();
      reset();
    },
  };
}

type OptionMetric = { el: HTMLElement; index: number; x: number; y: number; w: number; h: number };

const disabledOption = ':disabled, [aria-disabled="true"], [data-disabled]';
const selectedOption = '[aria-checked="true"], [aria-selected="true"]';

function wrapsRows(list: OptionMetric[]) {
  return list.length > 1 && !isColumnLayout(list) &&
    Math.min(...list.map(o => o.y + o.h / 2)) <= Math.max(...list.map(o => o.y - o.h / 2));
}

function isColumnLayout(list: OptionMetric[]) {
  return (
    list.length >= 2 &&
    Math.min(...list.map(o => o.x + o.w / 2)) > Math.max(...list.map(o => o.x - o.w / 2)) &&
    Math.max(...list.map(o => o.y)) - Math.min(...list.map(o => o.y)) > 0.5
  );
}

/**
 * A static track and a newly enabled lens both need direct drag handling.
 * GlassLens ignores pointerdown until its first intersection callback, so
 * keep a drag begun during that gap alive even if the lens wakes mid-press.
 */
export function installLensDragFallback(
  root: HTMLElement,
  orientation?: "horizontal" | "vertical",
  preview?: (index: number | null) => void,
) {
  const previousTouchAction = root.style.touchAction;
  let vertical = false;
  let finger = -1;
  let downX = 0;
  let downY = 0;
  let lastX = 0;
  let lastY = 0;
  let moved = false;
  let lensReady = false;
  let grid: OptionMetric[] | null = null;
  let suppressClick = false;
  let gestureAbort: AbortController | null = null;

  const options = (): OptionMetric[] => {
    // Compute geometry only at gesture boundaries. Pointer coordinates and
    // option centres are both in viewport space, even if the track scrolls.
    const list: OptionMetric[] = [];
    for (const [index, el] of root.querySelectorAll<HTMLElement>('[role="radio"], [role="tab"]').entries()) {
      const b = el.getBoundingClientRect();
      if (b.width && b.height) list.push({ el, index, x: b.left + b.width / 2, y: b.top + b.height / 2, w: b.width, h: b.height });
    }
    return list;
  };

  const syncOrientation = () => {
    if (orientation === "vertical" || orientation === "horizontal") {
      vertical = orientation === "vertical";
    } else {
      const attr = root.getAttribute("aria-orientation") ?? root.getAttribute("data-orientation");
      vertical = attr === "vertical" || attr === "horizontal" ? attr === "vertical" : isColumnLayout(options());
    }
    root.style.touchAction = vertical ? "pan-x" : "pan-y";
  };

  const nearest = (x: number, y: number, list: OptionMetric[]) => {
    // In a wrapped control, test the actual rectangles. A neighbouring
    // column can be much closer by centre while the pointer is still inside.
    const col = vertical && isColumnLayout(list);
    let best: OptionMetric | null = null;
    let bestDistance = Infinity;
    for (const o of list) {
      const distance = grid
        ? Math.hypot(Math.max(0, Math.abs(o.x - x) - o.w / 2), Math.max(0, Math.abs(o.y - y) - o.h / 2))
        : vertical
        ? Math.abs(o.y - y) + (col ? 0 : Math.max(0, Math.abs(o.x - x) - o.w / 2) * 4)
        : Math.abs(o.x - x) + Math.abs(o.y - y) * 4;
      if (distance < bestDistance) {
        bestDistance = distance;
        best = o;
      }
    }
    return best;
  };

  const endGesture = () => {
    if (grid) preview?.(null);
    grid = null;
    finger = -1;
    moved = false;
    gestureAbort?.abort();
    gestureAbort = null;
  };

  const onMove = (e: PointerEvent) => {
    if (e.pointerId !== finger) return;
    lastX = e.clientX;
    lastY = e.clientY;
    const dx = lastX - downX, dy = lastY - downY;
    if ((grid ? Math.hypot(dx, dy) : Math.abs(vertical ? dy : dx)) >= 4) moved = true;
    if (grid && moved) {
      const target = nearest(lastX, lastY, grid);
      preview?.(target && !target.el.matches(disabledOption) ? target.index : null);
    }
  };

  const onEnd = (e: PointerEvent) => {
    if (e.pointerId !== finger) return;
    const shouldCommit = e.type === "pointerup" && moved && root.isConnected && !root.closest("[hidden], [inert]");
    const near = shouldCommit ? nearest(Number.isFinite(e.clientX) ? e.clientX : lastX,
      Number.isFinite(e.clientY) ? e.clientY : lastY, options()) : null;
    suppressClick = moved;
    endGesture();
    if (near && !near.el.matches(disabledOption) && !near.el.matches(selectedOption)) {
      near.el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
      near.el.click();
    }
  };

  const onDown = (e: PointerEvent) => {
    if (e.button !== 0 || finger !== -1) return;
    suppressClick = false;
    const option = e.target instanceof Element ? e.target.closest<HTMLElement>('[role="radio"], [role="tab"]') : null;
    if (!option || !root.contains(option) || option.matches(disabledOption)) return;
    const list = preview ? options() : null;
    grid = list && wrapsRows(list) ? list : null;
    if (grid) {
      // The SDK follows one axis per press. Own this gesture in capture and
      // feed its lens a preview value, leaving native taps and focus intact.
      e.stopPropagation();
    } else if (lensReady) return;
    else syncOrientation();
    finger = e.pointerId;
    downX = lastX = e.clientX;
    downY = lastY = e.clientY;
    moved = false;
    gestureAbort = new AbortController();
    const { signal } = gestureAbort;
    window.addEventListener("pointermove", onMove, { signal });
    window.addEventListener("pointerup", onEnd, { signal });
    window.addEventListener("pointercancel", onEnd, { signal });
    root.addEventListener("dragstart", onDragStart, { signal });
    root.addEventListener("click", endGesture, { capture: true, signal });
    // The effective tier may already be static. In that case no React
    // unmount will cancel the drag when focus or window visibility is lost.
    window.addEventListener("blur", endGesture, { signal });
    window.addEventListener("keydown", event => {
      if (event.key === "Escape") {
        suppressClick = true;
        endGesture();
      }
    }, { signal });
    document.addEventListener("visibilitychange", endGesture, { signal });
    document.addEventListener("neuralframe-window-visibility", endGesture, { signal });
  };

  const onDragStart = (e: DragEvent) => {
    if (finger !== -1) e.preventDefault();
  };

  const onClick = (e: MouseEvent) => {
    // Both the SDK and the fallback commit a drag with .click(), which
    // leaves keyboard focus on the press origin. Only move existing track
    // focus, never steal it from a search field or another control.
    if (!e.isTrusted && e.target instanceof HTMLElement && root.contains(document.activeElement) &&
        e.target.matches('button[role="tab"], button[role="radio"]') && !e.target.matches(disabledOption)) {
      e.target.focus({ preventScroll: true });
    }
    // A touch pointer can click its original button after an implicit
    // capture. The drag already made its single choice on pointerup.
    if (suppressClick && e.isTrusted && e.detail > 0) {
      suppressClick = false;
      e.preventDefault();
      e.stopPropagation();
    }
  };
  root.addEventListener("pointerdown", onDown, true);
  root.addEventListener("click", onClick, true);
  // Touch scrolling is decided before pointerdown. Reserve both axes only
  // on a wrapped track, and keep ordinary rows scrollable in the page.
  const layout = preview && new ResizeObserver(() => {
    root.toggleAttribute("data-nav-grid", wrapsRows(options()));
  });
  layout?.observe(root);

  let orientationObserver: MutationObserver | undefined;
  let readiness: IntersectionObserver | undefined;
  function disconnect() {
    orientationObserver?.disconnect();
    readiness?.disconnect();
    orientationObserver = undefined;
    readiness = undefined;
  }
  return {
    sync(staticLens: boolean) {
      disconnect();
      lensReady = false;
      if (staticLens) {
        endGesture();
        syncOrientation();
        orientationObserver = new MutationObserver(syncOrientation);
        orientationObserver.observe(root, { attributes: true, attributeFilter: ["aria-orientation", "data-orientation"] });
        return;
      }
      // The child lens registers its intersection observer first. Once both
      // see this track, leave all new presses to the lens. An in-flight
      // fallback drag keeps only its own temporary window listeners.
      readiness = new IntersectionObserver(([entry], observer) => {
        if (observer !== readiness || !entry.isIntersecting) return;
        observer.disconnect();
        readiness = undefined;
        lensReady = true;
      });
      readiness.observe(root);
    },
    dispose() {
      endGesture();
      disconnect();
      root.removeEventListener("pointerdown", onDown, true);
      root.removeEventListener("click", onClick, true);
      layout?.disconnect();
      root.removeAttribute("data-nav-grid");
      root.style.touchAction = previousTouchAction;
    },
  };
}
