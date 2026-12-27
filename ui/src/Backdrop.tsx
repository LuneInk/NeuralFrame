import { useLayoutEffect, useRef } from "react";
import { animateMotion } from "./motion";
import { onWindowVisibility, windowHidden } from "./windowVisibility";
import { toneBackdrop } from "./backdropPixels";
import { pictureChanged } from "./components/liquid-glass/snapshot-history";
import { backdropChanged, readableCanvases } from "./components/liquid-glass/snapshot-sources";

const coverChanged = "neuralframe-cover-changed";
const layers = new WeakMap<HTMLElement, HTMLCanvasElement>();

// Read the finished picture, not a reconstruction of the scrolling DOM. Both
// the visible background and the refraction pass use these exact pixels.
export function backdropFor(host: Element) {
  const detail = host.closest(".game-detail");
  const cover = detail?.querySelector<HTMLElement>(".game-detail-backdrop");
  const layer = cover && layers.has(cover) ? cover : document.querySelector<HTMLElement>(".app-backdrop");
  return layer && layers.get(layer);
}

export function setGameBackdrop(section: HTMLElement, image: HTMLImageElement | null) {
  section.querySelector(".game-detail-backdrop")?.dispatchEvent(new CustomEvent(coverChanged, { detail: image }));
}

function compose(width: number, height: number, image: HTMLImageElement | null, light: boolean) {
  // A low-frequency picture needs very few texels even on a high-DPI display.
  const scale = Math.min(.22, 360 / Math.max(width, height));
  const canvas = document.createElement("canvas");
  const w = canvas.width = Math.max(1, Math.round(scale * width));
  const h = canvas.height = Math.max(1, Math.round(scale * height));
  const ctx = canvas.getContext("2d", { alpha: false, willReadFrequently: true });
  if (!ctx) return;
  const theme = getComputedStyle(document.documentElement);
  const color = (token: string) => theme.getPropertyValue("--pool-" + token).trim();
  ctx.fillStyle = color("base");
  ctx.fillRect(0, 0, w, h);
  const pool = (token: string, x: number, y: number, rx: number, ry: number) => {
    ctx.save();
    ctx.translate(w * x, h * y);
    ctx.scale(w * rx, h * ry);
    const gradient = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
    // Canvas gradients interpolate unpremultiplied channels. Fade to the
    // same hue at zero alpha so the light theme does not get a grey ring.
    ctx.fillStyle = color(token);
    const hue = ctx.fillStyle;
    gradient.addColorStop(0, hue);
    gradient.addColorStop(1, hue + "00");
    ctx.fillStyle = gradient;
    ctx.fillRect(-1, -1, 2, 2);
    ctx.restore();
  };
  pool("blue", .12, .04, .59, .68);
  pool("pearl", .79, .87, .55, .59);
  pool("mint", .24, .85, .43, .53);
  pool("peach", .85, .10, .44, .52);
  if (image) {
    if (!image.naturalWidth || !image.naturalHeight) return;
    // Crop before filtering to bound memory even for a very large poster.
    // Overscan keeps the edge of the blur kernel outside the visible area.
    const radius = 32 * scale;
    const pad = Math.ceil(3 * radius);
    const input = document.createElement("canvas");
    input.width = w + 2 * pad;
    input.height = h + 2 * pad;
    const crop = input.getContext("2d", { willReadFrequently: true });
    if (!crop) return;
    const fit = Math.max(w / image.naturalWidth, h / image.naturalHeight) * 1.12;
    const dw = image.naturalWidth * fit, dh = image.naturalHeight * fit;
    crop.imageSmoothingQuality = "high";
    crop.drawImage(image, (input.width - dw) / 2, (input.height - dh) / 2, dw, dh);
    // Preserve directional light even for monochrome artwork.
    ctx.save();
    if (light) {
      ctx.fillStyle = "rgb(255 255 255 / 52%)";
      ctx.fillRect(0, 0, w, h);
    }
    ctx.globalAlpha = light ? .17 : .28;
    ctx.filter = `blur(${radius}px) saturate(1.5)`;
    ctx.drawImage(input, -pad, -pad);
    ctx.restore();
  }
  const picture = ctx.getImageData(0, 0, w, h);
  toneBackdrop(picture.data, light);
  ctx.putImageData(picture, 0, 0);
  readableCanvases.add(canvas);
  pictureChanged(canvas);
  return canvas;
}

export function Backdrop({ cover = false }: { cover?: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const layer = ref.current!;
    const root = document.documentElement;
    let image: HTMLImageElement | null = null;
    let previous = "";
    let fade: Animation | undefined;
    let resize: number | undefined;
    let missing: number | undefined;
    // Only the game section samples its own cover. The application backdrop is global.
    const notify = () => document.dispatchEvent(new CustomEvent(backdropChanged, {
      detail: cover ? layer.closest(".game-detail") : null,
    }));
    const change = (next: HTMLCanvasElement | undefined, blend: boolean) => {
      const old = layers.get(layer);
      if (!old && !next) return;
      fade?.finish();
      layer.replaceChildren(...(old ? [old] : []));
      if (next) {
        layers.set(layer, next);
        layer.append(next);
      } else {
        layers.delete(layer);
      }
      const target = next ?? old!;
      fade = blend ? animateMotion(target, next ? [{ opacity: 0 }, { opacity: 1 }] : [{ opacity: 1 }, { opacity: 0 }],
        { duration: 240, easing: "ease-out" }) : undefined;
      const current = fade;
      const retire = () => {
        old?.remove();
        if (current && current === fade && layer.isConnected) {
          fade = undefined;
          notify();
        }
      };
      if (fade) void fade.finished.then(retire, retire);
      else retire();
      notify();
    };
    function draw(blend = false) {
      clearTimeout(resize);
      if (root.dataset.backdrop === "solid" || cover && (root.dataset.backdrop !== "cover" || !image)) {
        previous = "";
        change(undefined, blend);
        return;
      }
      if (windowHidden()) return;
      const w = layer.clientWidth, h = layer.clientHeight;
      if (!w || !h) {
        // A hidden editor can cross a theme change before it becomes visible.
        if (previous && !previous.endsWith("/" + root.dataset.theme)) {
          previous = "";
          change(undefined, false);
        }
        return;
      }
      const key = [w, h, window.devicePixelRatio, root.dataset.theme].join("/");
      if (key === previous) return;
      previous = key;
      try {
        change(compose(w, h, image, root.dataset.theme === "light"), blend);
      } catch {
        // A corrupt or cross-origin image can fail decoding or taint a canvas.
        // Leave the global mesh in place and never upload an unreadable bitmap.
        change(undefined, false);
      }
    }
    const schedule = () => {
      clearTimeout(resize);
      // The existing canvas scales with its box throughout a live resize.
      resize = window.setTimeout(() => draw(), 90);
    };
    const artwork = (event: Event) => {
      clearTimeout(missing);
      image = (event as CustomEvent<HTMLImageElement | null>).detail;
      previous = "";
      // Artwork reports null while switching sources. Avoid a flash of the
      // mesh if the replacement decodes immediately.
      if (!image && layers.has(layer)) missing = window.setTimeout(() => draw(true), 90);
      else draw(true);
    };
    if (cover) {
      layer.addEventListener(coverChanged, artwork);
      const loaded = layer.parentElement?.querySelector<HTMLImageElement>(".game-identity .artwork img");
      if (loaded?.naturalWidth) image = loaded;
    }
    const observer = new ResizeObserver(() => {
      if (!previous) draw();
      else schedule();
    });
    observer.observe(layer);
    const preferences = new MutationObserver(() => draw());
    preferences.observe(root, { attributes: true, attributeFilter: ["data-theme", "data-backdrop"] });
    const offWindow = onWindowVisibility(() => { if (!windowHidden()) draw(); });
    window.addEventListener("resize", schedule);
    draw();
    return () => {
      clearTimeout(resize);
      clearTimeout(missing);
      offWindow();
      observer.disconnect();
      preferences.disconnect();
      layer.removeEventListener(coverChanged, artwork);
      window.removeEventListener("resize", schedule);
      fade?.finish();
      fade = undefined;
      layers.delete(layer);
      layer.replaceChildren();
    };
  }, [cover]);
  return <div ref={ref} className={cover ? "game-detail-backdrop" : "app-backdrop"} aria-hidden="true" />;
}
