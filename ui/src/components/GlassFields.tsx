import { Switch as OfficialSwitch } from "@/components/liquid-glass/controls/Switch";
import { RangeSlider as OfficialRangeSlider } from "@/components/liquid-glass/controls/RangeSlider";
import { Checkbox as OfficialCheckbox } from "@/components/liquid-glass/controls/Checkbox";
import { getGlassMotionProfile } from "../glassMotion";
import { useEffectiveMotionTier } from "./GlassControls";

export function Switch({
  "aria-describedby": descriptionId,
  checked,
  disabled = false,
  onChange,
  "aria-label": label,
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
  "aria-label"?: string;
  "aria-describedby"?: string;
}) {
  const tier = useEffectiveMotionTier();
  const profile = getGlassMotionProfile(tier);
  return (
    <span className="nf-switch-bare">
      <OfficialSwitch
        aria-describedby={descriptionId}
        checked={checked}
        disabled={disabled}
        onChange={onChange}
        label={label || ""}
        size="sm"
        {...profile.switchProps}
      />
    </span>
  );
}

export function Checkbox({
  checked,
  disabled = false,
  onChange,
  "aria-label": label,
  className = "",
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
  "aria-label"?: string;
  className?: string;
}) {
  const tier = useEffectiveMotionTier();
  const profile = getGlassMotionProfile(tier);
  return (
    <span data-disabled={disabled ? "" : undefined} className={`nf-checkbox-bare ${className}`.trim()}>
      <OfficialCheckbox
        checked={checked}
        disabled={disabled}
        onChange={onChange}
        label={label || ""}
        size="sm"
        {...profile.checkboxProps}
      />
    </span>
  );
}

export function RangeSlider({
  min,
  max,
  step,
  value,
  onValueChange,
  "aria-label": label,
}: {
  min: number;
  max: number;
  step: number;
  value: number;
  onValueChange: (value: number) => void;
  "aria-label": string;
}) {
  const tier = useEffectiveMotionTier();
  const profile = getGlassMotionProfile(tier);
  return (
    <div className="nf-slider-bare">
      <OfficialRangeSlider
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={onValueChange}
        label={label}
        showValue={false}
        size="sm"
        {...profile.sliderProps}
      />
    </div>
  );
}
