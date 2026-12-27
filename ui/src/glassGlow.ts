import { motionFrames } from "./motionFrames.ts";
import { onWindowVisibility, windowHidden } from "./windowVisibility";
import { fullMotion, motionEnabled } from "./motion";

const CARD_SELECTOR = [
  ".card-face",
  ".addon-entry",
  ".game-overview",
  ".game-setup",
  ".graphics-module",
  ".route-card",
  ".pipeline-row",
  ".vram-bar",
  ".diag-table",
  ".check-card",
  ".home-continue",
  ".home-panel",
  ".overlay-workbench",
  ".overlay-management",
].join(", ");

export function installGlassSpecular() {
  if (typeof window === "undefined" || !window.matchMedia("(hover: hover)").matches) return;
  let pendingCard: HTMLElement | null = null;
  let pendingX = 0;
  let pendingY = 0;
  let raf = 0;

  const write = (el: HTMLElement, prop: string, value: string) => {
    if (el.style.getPropertyValue(prop) !== value) el.style.setProperty(prop, value);
  };
  const update = (el: HTMLElement | null, r: DOMRect | undefined) => {
    if (!el || !r) return;
    write(el, "--gx", `${(pendingX - r.left).toFixed(1)}px`);
    write(el, "--gy", `${(pendingY - r.top).toFixed(1)}px`);
  };

  const flush = () => {
    raf = 0;
    if (!motionEnabled()) return;
    const tilt = pendingCard?.classList.contains("card-face");
    const frame = tilt ? pendingCard?.parentElement : pendingCard;
    const cardBounds = frame?.isConnected ? frame.getBoundingClientRect() : undefined;
    update(pendingCard, cardBounds);
    if (tilt && pendingCard && cardBounds?.width && cardBounds.height) {
      const range = fullMotion() ? 1 : .58;
      const normalized = (v: number) => (Math.max(-1, Math.min(1, 2 * v - 1)) * range).toFixed(3);
      write(pendingCard, "--tilt-x", normalized((pendingX - cardBounds.left) / cardBounds.width));
      write(pendingCard, "--tilt-y", normalized((pendingY - cardBounds.top) / cardBounds.height));
    }
  };

  window.addEventListener(
    "pointermove",
    (event) => {
      if (event.pointerType === "touch") return;
      if (!motionEnabled()) return;
      if (!(event.target instanceof Element)) return;
      pendingCard = event.target.closest<HTMLElement>(CARD_SELECTOR);
      if (!pendingCard || pendingCard.closest("[data-scrolling]")) return;
      pendingX = event.clientX;
      pendingY = event.clientY;
      if (!raf) raf = motionFrames.input(flush);
    },
    { passive: true },
  );
  const clear = () => {
    motionFrames.cancel(raf);
    raf = 0;
    pendingCard = null;
  };
  window.addEventListener("blur", clear);
  document.documentElement.addEventListener("pointerleave", clear);
  onWindowVisibility(() => { if (windowHidden()) clear(); });
}
