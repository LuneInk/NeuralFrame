import { NavHighlight } from "./components/NavHighlight";
import { type CSSProperties, type ReactNode } from "react";
import { navigateRadioGroup } from "./components";
import { GlassNavTrack } from "./components/GlassControls";

export function SlidingSegments<T extends string>({ className, label, value, items, onChange }: {
  className: string; label: string; value: T;
  items: { value: T; label: ReactNode; ariaLabel?: string }[]; onChange: (value: T) => void;
}) {
  const selected = items.findIndex(item => item.value === value);

  return (
    <div
      role="radiogroup"
      aria-label={label}
      data-glass-host=""
      className={`sliding-segments relative isolate rounded-full ${className}`}
      data-value={value}
      style={{ "--segment-count": items.length } as CSSProperties}
      onKeyDown={navigateRadioGroup}
    >
      <GlassNavTrack value={value} />
      {items.map((item, index) => {
        const isSelected = selected === index;
        return (
          <button
            key={item.value}
            type="button"
            role="radio"
            aria-label={item.ariaLabel}
            aria-checked={isSelected}
            tabIndex={Math.max(0, selected) === index ? 0 : -1}
            onClick={() => { if (index !== selected) onChange(item.value); }}
          >
            {isSelected && (
              <NavHighlight />
            )}
            <span className="relative z-20">{item.label}</span>
          </button>
        );
      })}
    </div>
  );
}
