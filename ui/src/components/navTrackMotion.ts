import { motionEnabled } from "../motion";
import { getGlassEngine } from "./liquid-glass/engine";
import { stretchGlass } from "./liquid-glass/glass-layer";
import { createTabBarMotion } from "./liquid-glass/glass-tab-bar-motion";

// The SDK's tab bar reserves this much room for the stretched ends.
const STRETCH = .18;

/** Share GlassTabBar's base motion. GlassLens and the actual radio/tab
 * buttons keep sole ownership of selection, including drag cancellation. */
export function installNavStretch(host: HTMLElement) {
  let stop: (() => void) | undefined;
  const press = (event: PointerEvent) => {
    if (event.button !== 0 || !event.isPrimary || !host.hasAttribute("data-glass-ready") ||
        !motionEnabled()) return;
    const button = event.target instanceof Element && event.target.closest('[role="tab"], [role="radio"]');
    if (!button || button.matches(':disabled, [aria-disabled="true"], [data-disabled]')) return;
    const buttons = [...host.querySelectorAll<HTMLElement>('[role="tab"], [role="radio"]')];
    if (buttons.some(el => el.offsetTop !== buttons[0].offsetTop)) return;
    const engine = getGlassEngine();
    if (!engine) return;
    stop?.();
    const box = host.getBoundingClientRect();
    const selected = buttons.findIndex(el => el.matches('[aria-selected="true"], [aria-checked="true"]'));
    const motion = createTabBarMotion({
      w: host.offsetWidth, h: host.offsetHeight,
      slots: buttons.map(el => ({ x: el.offsetLeft + el.offsetWidth / 2, w: el.offsetWidth, off: el.matches(":disabled") })),
    }, Math.max(0, selected));
    const local = (e: PointerEvent) => ({ x: e.clientX - box.left, y: e.clientY - box.top });
    if (!motion.press(local(event))) return;
    const gesture = new AbortController();
    const { signal } = gesture;
    const { translate } = host.style;
    let drive: (() => void) | undefined;
    let last = "";
    let still = 0;
    // Pressing a different label is a pending tap. Keep the original
    // highlight anchored until the pointer actually starts to drag.
    let active = false;
    stop = () => {
      gesture.abort();
      drive?.();
      host.style.translate = translate;
      host.style.removeProperty("--nav-stretch");
      if (active) stretchGlass(host, 1, 1, STRETCH);
      stop = undefined;
    };
    const step = (dt: number) => {
      const { bar, moving } = motion.step(dt);
      if (!moving || !host.hasAttribute("data-glass-ready")) {
        stop?.();
        return false;
      }
      const shift = `${bar.x.toFixed(3)}px ${bar.y.toFixed(3)}px`;
      const zoom = `${bar.sx.toFixed(5)}, ${bar.sy.toFixed(5)}`;
      // GlassTabBar reports moving for the whole press. A stationary
      // pointer needs no more paints until it moves or is released.
      if (motion.held && last === shift + zoom) {
        if (++still < 3) return true;
        drive = undefined;
        return false;
      }
      last = shift + zoom;
      still = 0;
      host.style.translate = shift;
      // GlassLens measures labels in viewport pixels but draws within the
      // unscaled track. Stretching those labels twice cuts off the last badge.
      host.style.setProperty("--nav-stretch", zoom);
      stretchGlass(host, bar.sx, bar.sy, STRETCH);
      return true;
    };
    const run = () => {
      if (!active) stretchGlass(host, 1, 1, STRETCH);
      active = true;
      drive ??= engine.drive(step);
    };
    const release = (e: PointerEvent) => {
      if (e.pointerId !== event.pointerId) return;
      if (!active) return stop?.();
      gesture.abort();
      motion.release(e.type === "pointerup");
      run();
    };
    window.addEventListener("pointermove", e => {
      if (e.pointerId !== event.pointerId) return;
      if (!active && Math.abs(e.clientX - event.clientX) < 4) return;
      motion.move(local(e));
      run();
    }, { signal });
    window.addEventListener("pointerup", release, { signal });
    window.addEventListener("pointercancel", release, { signal });
    window.addEventListener("blur", stop, { signal });
    document.addEventListener("visibilitychange", stop, { signal });
    if (button === buttons[selected]) run();
  };
  host.addEventListener("pointerdown", press);
  return () => {
    host.removeEventListener("pointerdown", press);
    stop?.();
  };
}
