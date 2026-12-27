import { useEffect, useRef, useState, useSyncExternalStore, type ComponentProps, type ReactNode } from "react";
import { GlassButton as OfficialGlassButton, type GlassButtonSize } from "@/components/liquid-glass/glass-button";
import { GlassLayer } from "@/components/liquid-glass/glass-layer";
import { GlassLens as OfficialGlassLens } from "@/components/liquid-glass/glass-lens";
import type { MotionQuality } from "../motionPreferences";
import { getEffectiveMotionQuality, getMotionStatus, subscribeMotion } from "../motion";
import { getGlassMotionProfile, installLensDragFallback } from "../glassMotion";
import { installNavStretch } from "./navTrackMotion";

const SERVER_MOTION_TIER: MotionQuality = "balanced";
export function useEffectiveMotionTier(): MotionQuality {
  return useSyncExternalStore(subscribeMotion, getEffectiveMotionQuality, () => SERVER_MOTION_TIER);
}

const configuredTier = () => getMotionStatus().quality;

const themeListeners = new Set<() => void>();
let themeObserver: MutationObserver | null = null;
function subscribeTheme(listener: () => void) {
  themeListeners.add(listener);
  if (!themeObserver && typeof document !== "undefined") {
    themeObserver = new MutationObserver(() => {
      themeListeners.forEach((fn) => fn());
    });
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  }
  return () => {
    themeListeners.delete(listener);
    if (!themeListeners.size && themeObserver) {
      themeObserver.disconnect();
      themeObserver = null;
    }
  };
}
const getThemeSnapshot = () => (typeof document !== "undefined" ? document.documentElement.dataset.theme || "dark" : "dark");

type NavTrackProps = Omit<ComponentProps<typeof OfficialGlassLens>, "surface"> & {
  /** Wrapped tracks can move the highlight without committing a tab or changing a setting. */
  children?: (highlight: (index: number, selected: boolean) => boolean) => ReactNode;
};

export function GlassNavTrack({ children, ...props }: NavTrackProps) {
  const theme = useSyncExternalStore(subscribeTheme, getThemeSnapshot, () => "dark");
  // A temporary pause changes input and animation, not the backing textures.
  const tier = useSyncExternalStore(subscribeMotion, configuredTier, () => SERVER_MOTION_TIER);
  const profile = getGlassMotionProfile(tier);
  const staticLens = useEffectiveMotionTier() === "reduced";
  const rail = props.orientation === "vertical";
  const canWrap = !!children;
  const [preview, setPreview] = useState<number | null>(null);
  const [lensSession, setLensSession] = useState(0);
  const probeRef = useRef<HTMLSpanElement>(null);
  const fallback = useRef<ReturnType<typeof installLensDragFallback> | null>(null);

  // The sidebar's right rim sees the neighbouring page, even if the rail itself
  // has not moved. Refresh that glass independently of the game's cover image.
  useEffect(() => {
    if (rail) probeRef.current?.parentElement?.dispatchEvent(new Event("glass-measure"));
  }, [rail, props.value]);

  useEffect(() => {
    const root = probeRef.current?.parentElement;
    if (props.disabled || !root) return;
    const drag = installLensDragFallback(root, props.orientation, canWrap ? setPreview : undefined);
    fallback.current = drag;
    return () => {
      drag.dispose();
      fallback.current = null;
    };
  }, [props.disabled, props.orientation, canWrap]);

  useEffect(() => {
    fallback.current?.sync(staticLens);
  }, [props.disabled, props.orientation, staticLens, theme, canWrap]);

  useEffect(() => {
    const root = probeRef.current?.parentElement;
    if (root && !staticLens && !rail && !props.disabled) return installNavStretch(root);
  }, [props.disabled, rail, staticLens, theme]);

  useEffect(() => {
    const root = probeRef.current?.parentElement;
    if (!root || !canWrap || staticLens) return;
    // The SDK snaps after keyboard use until it receives a pointerdown.
    // Grid presses belong to our two-axis handler, so start a fresh lens
    // only on the first such press after keyboard navigation.
    const resume = () => {
      if (root.hasAttribute("data-nav-grid")) setLensSession(session => session + 1);
    };
    const onKey = () => root.addEventListener("pointerdown", resume, { once: true, capture: true });
    root.addEventListener("keydown", onKey, true);
    return () => {
      root.removeEventListener("keydown", onKey, true);
      root.removeEventListener("pointerdown", resume, true);
    };
  }, [canWrap, staticLens, props.disabled]);

  return (
    <>
      {!(rail && profile.lensDisabled) && (
        <GlassLayer surface={rail ? "frosted" : "hybrid"} swell={false} optics={profile.navTrack}
          floating={!rail} flash={rail ? undefined : .25}
          slack={!rail && !profile.lensDisabled ? { x: 40, y: 40, fixedWidth: true } : 0} />
      )}
      <OfficialGlassLens key={`${theme}:${lensSession}`} surface="frosted" {...props}
        value={preview === null ? props.value : `preview:${preview}`} disabled={profile.lensDisabled || props.disabled} paused={staticLens} />
      {!props.disabled && <span ref={probeRef} hidden aria-hidden="true" style={{ display: "none" }} />}
      {children?.((index, selected) => preview === null ? selected : preview === index)}
    </>
  );
}

export type NeuralGlassButtonProps = Omit<ComponentProps<typeof OfficialGlassButton>, "material" | "size" | "icon"> & {
  variant?: "clear" | "tinted" | "danger";
  size?: GlassButtonSize;
  loading?: boolean;
  icon?: ReactNode;
};

export function GlassButton({
  variant = "clear",
  size = "sm",
  loading = false,
  disabled = false,
  icon,
  iconPosition = "start",
  pull = true,
  className = "",
  children,
  ...props
}: NeuralGlassButtonProps) {
  const isTinted = variant === "tinted";
  const isDanger = variant === "danger";
  // Press illumination is adjusted on the glass canvas in liquid-glass.css.
  const variantClasses = isTinted
    ? "primary bg-[#2a54d2] text-white dark:bg-[#2f5ce0] dark:text-white"
    : isDanger
      ? "danger text-[#b42318]! dark:text-[#ff9c95]!"
      : "";
  const wrappedIcon = icon ? (
    <span className={loading ? "refresh-spinning" : "glass-button-icon"} aria-hidden="true">
      {icon}
    </span>
  ) : undefined;
  return (
    <OfficialGlassButton
      material={isTinted ? "tinted" : "clear"}
      size={size}
      icon={wrappedIcon}
      iconPosition={iconPosition}
      pull={pull}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      data-glass-variant={variant}
      className={`${variantClasses} ${className}`.trim()}
      {...props}
    >
      {children}
    </OfficialGlassButton>
  );
}
