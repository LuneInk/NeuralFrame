import { useLayoutEffect, useState, useSyncExternalStore, type ComponentProps, type KeyboardEvent, type RefObject } from "react";
import { getMotionStatus, subscribeMotion } from "./motion";
import { Search } from "lucide-react";
import { createGlassCanvas } from "@/components/liquid-glass/canvas-size";
import { GlassLayer } from "@/components/liquid-glass/glass-layer";
import { GlassInput, type GlassInputProps } from "@/components/liquid-glass/glass-input";
import { t } from "./i18n";

// The hybrid face reads text behind the field and can keep fading after a
// hidden page returns. A fixed frost keeps static searches legible without
// the delayed text-cover pass. Temporary window blur must not restyle it.
const fieldSurface = () => getMotionStatus().quality === "reduced" ? "frosted" : "hybrid";

// Hint space depends on the locale, font and adjacent controls (including
// the filter count). Measure the text area itself, not the window.
function useSearchHint(input: RefObject<HTMLInputElement | null>, placeholder: string, label: string) {
  const [hint, setHint] = useState(placeholder);
  useLayoutEffect(() => {
    const field = input.current;
    if (!field) return;
    // measureText only needs the font state, never a backing bitmap.
    const metrics = createGlassCanvas().getContext("2d");
    if (!metrics) return;
    const candidates = [...new Set([placeholder, label, t("搜索")])];
    const fit = () => {
      if (field.value || !field.clientWidth) return;
      const style = getComputedStyle(field, "::placeholder");
      metrics.font = style.font || `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
      const width = field.clientWidth - 2;
      setHint(candidates.find(text => metrics.measureText(text).width <= width) ?? "");
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(field);
    return () => observer.disconnect();
  }, [input, label, placeholder]);
  return hint;
}

export function LibrarySearch({ input, label, placeholder, tooltip, value, change, onKeyDown, size = "lg", className = "", inputType = "search" }: {
  input: RefObject<HTMLInputElement | null>; label: string; placeholder: string; tooltip?: string; value: string;
  change: (value: string) => void; onKeyDown?: (event: KeyboardEvent<HTMLInputElement>) => void;
  size?: "sm" | "md" | "lg"; className?: string; inputType?: "search" | "text";
}) {
  const glassSize = size === "lg" ? "md" : "sm";
  const surface = useSyncExternalStore(subscribeMotion, fieldSurface);
  const hint = useSearchHint(input, placeholder, label);
  tooltip ??= hint !== placeholder ? placeholder : undefined;
  const tooltipProps = tooltip ? { "data-tooltip": tooltip, "aria-description": tooltip } : {};
  return (
    <GlassInput
      ref={input}
      surface={surface}
      size={glassSize}
      type={inputType}
      aria-label={label}
      placeholder={hint}
      {...tooltipProps}
      value={value}
      onValueChange={(next) => change(next)}
      start={<Search size={15} aria-hidden="true" />}
      clearable
      clearLabel={t("清除搜索")}
      shake={false}
      className={`library-search w-full min-w-0 ${className}`.trim()}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
        if (event.key === "Escape" && value) {
          event.preventDefault();
          event.stopPropagation();
          change("");
        } else {
          onKeyDown?.(event);
        }
      }}
    />
  );
}

export function TextField({ className = "w-full", ...props }: GlassInputProps) {
  const surface = useSyncExternalStore(subscribeMotion, fieldSurface);
  return <GlassInput size="sm" surface={surface} shake={false}
    className={`min-w-0 ${className}`} {...props} />;
}

export function TextArea(props: ComponentProps<"textarea">) {
  const surface = useSyncExternalStore(subscribeMotion, fieldSurface);
  return <span data-glass-host="" className="nf-text-area relative isolate flex w-full min-w-0 rounded-2xl">
    <GlassLayer surface={surface} swell={false} />
    <textarea {...props} />
  </span>;
}
